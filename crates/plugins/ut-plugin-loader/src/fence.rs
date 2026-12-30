//! Running a plugin loaded from a file where it can't do harm.
//!
//! The signature says who made a plugin, not that it behaves. So its code
//! never runs in the terminal's own process: the front end starts itself
//! again with [`HOST_ARGUMENT`], that second process gives up nearly
//! everything the system offers, and only then opens the library (a
//! library's own start-up code runs the moment it's opened).
//!
//! What is left to it: its memory, the system's libraries to read, and two
//! pipes to the terminal. It has no files of the user's, no network, no
//! other programs, and none of the terminal's environment. Landlock covers
//! files and local sockets, a seccomp list of allowed calls the rest. If
//! the system can't do either, the plugin isn't loaded.
//!
//! The terminal never waits for a plugin: calls go through a queue on a
//! thread of its own, and one that doesn't answer for [`PATIENCE`] is ended.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ut_plugin_api::PluginAction;
use ut_plugin_signing::{Keyring, SignedManifest};

use crate::{decode_action, encode_action, LoadError};

/// The only argument of the second process.
pub const HOST_ARGUMENT: &str = "--zohara-plugin-host";
/// How long a plugin may think about one call.
pub const PATIENCE: Duration = Duration::from_secs(5);
/// Calls waiting for a slow plugin; further ones are left out.
const QUEUE: usize = 64;
/// The longest answer accepted.
const LONGEST: usize = 64 * 1024;
/// Where the second process finds the library.
const LIBRARY_FD: RawFd = 3;

/// A plugin running behind the fence.
pub struct FencedPlugin {
    id: String,
    capabilities: Vec<String>,
    calls: Option<SyncSender<(u8, String)>>,
    answers: Receiver<PluginAction>,
    child: Arc<Mutex<Child>>,
    /// When the call being worked on began, in ms since `started`, or 0.
    busy_since: Arc<AtomicU64>,
    started: Instant,
    ended: bool,
}

impl FencedPlugin {
    /// Check the library against its manifest, then start it. `host` is a
    /// program that calls [`host_if_asked`] first thing.
    pub fn start(path: &Path, signed: &SignedManifest, keyring: &Keyring, host: &Path) -> Result<FencedPlugin, LoadError> {
        let library = crate::checked_copy(path, signed, keyring)?;
        let mut command = Command::new(host);
        command.arg(HOST_ARGUMENT).env_clear().current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let fd = library.as_raw_fd();
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // dup2 onto itself would keep close-on-exec set.
                if fd == LIBRARY_FD {
                    check(libc::fcntl(fd, libc::F_SETFD, 0))?;
                } else {
                    check(libc::dup2(fd, LIBRARY_FD))?;
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let (Some(mut to), Some(mut from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(LoadError::Refused("no pipes".into()));
        };
        let child = Arc::new(Mutex::new(child));
        let (calls, waiting) = sync_channel::<(u8, String)>(QUEUE);
        let (hello, ready) = sync_channel(1);
        let (answer, answers) = std::sync::mpsc::channel();
        let (busy_since, started) = (Arc::new(AtomicU64::new(0)), Instant::now());
        let busy = busy_since.clone();
        std::thread::Builder::new().name("plugin".into()).spawn(move || {
            if hello.send(receive(&mut from)).is_err() {
                return;
            }
            while let Ok((kind, text)) = waiting.recv() {
                busy.store((started.elapsed().as_millis() as u64).max(1), Ordering::Relaxed);
                let wire = send(&mut to, kind, &text).and_then(|_| receive(&mut from));
                busy.store(0, Ordering::Relaxed);
                let Ok((_, wire)) = wire else { return };
                let action = decode_action(&wire);
                if action != PluginAction::None && answer.send(action).is_err() {
                    return;
                }
            }
        })?;
        let mut plugin =
            FencedPlugin { id: String::new(), capabilities: signed.manifest.requested_capabilities.clone(), calls: Some(calls), answers, child, busy_since, started, ended: false };
        match ready.recv_timeout(PATIENCE) {
            Ok(Ok((b'K', id))) => plugin.id = id,
            Ok(Ok((_, why))) => return Err(LoadError::Refused(why)),
            _ => return Err(LoadError::Refused("it ended or didn't answer while starting".into())),
        }
        Ok(plugin)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Does the plugin's signed manifest list `capability`?
    pub fn may(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }

    pub fn on_command(&self, command: &str) {
        self.call(b'C', command);
    }

    pub fn on_output(&self, chunk: &str) {
        self.call(b'O', chunk);
    }

    fn call(&self, kind: u8, text: &str) {
        if let Some(calls) = &self.calls {
            let _ = calls.try_send((kind, text.to_string()));
        }
    }

    /// What it answered since the last time. `Err` once, when it has ended.
    pub fn answers(&mut self) -> Result<Vec<PluginAction>, String> {
        let mut out = Vec::new();
        loop {
            match self.answers.try_recv() {
                Ok(action) => out.push(action),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) if out.is_empty() && !self.ended => {
                    self.ended = true;
                    return Err(format!("the plugin {} has stopped", self.id));
                }
                Err(TryRecvError::Disconnected) => break,
            }
        }
        let since = self.busy_since.load(Ordering::Relaxed);
        if since != 0 && !self.ended && self.started.elapsed().as_millis() as u64 > since + PATIENCE.as_millis() as u64 {
            self.ended = true;
            self.stop();
            return Err(format!("the plugin {} didn't answer and was stopped", self.id));
        }
        Ok(out)
    }

    pub fn has_ended(&self) -> bool {
        self.ended
    }

    fn stop(&self) {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for FencedPlugin {
    fn drop(&mut self) {
        self.calls = None;
        self.stop();
    }
}

fn send(to: &mut impl Write, kind: u8, text: &str) -> io::Result<()> {
    let mut frame = vec![kind];
    frame.extend((text.len() as u32).to_le_bytes());
    frame.extend(text.as_bytes());
    to.write_all(&frame)?;
    to.flush()
}

fn receive(from: &mut impl Read) -> io::Result<(u8, String)> {
    let mut head = [0u8; 5];
    from.read_exact(&mut head)?;
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; length];
    from.read_exact(&mut text)?;
    Ok((head[0], String::from_utf8_lossy(&text).into_owned()))
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Be the second process, if this one was started as it; otherwise return.
/// Front ends call this before anything else.
pub fn host_if_asked() {
    if std::env::args_os().nth(1).is_some_and(|a| a == HOST_ARGUMENT) {
        host();
        std::process::exit(0);
    }
}

fn host() {
    // SAFETY: this process owns descriptors 0 and 1. They are moved away so
    // that a plugin printing something can't disturb the conversation.
    let (mut from, mut to) = unsafe {
        // Nothing else of the terminal's may come along.
        if libc::syscall(libc::SYS_close_range, LIBRARY_FD + 1, u32::MAX, 0) < 0 {
            return;
        }
        let from = libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 10);
        let to = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 10);
        if from < 0 || to < 0 || libc::dup2(2, 0) < 0 || libc::dup2(2, 1) < 0 {
            return;
        }
        (std::fs::File::from(OwnedFd::from_raw_fd(from)), std::fs::File::from(OwnedFd::from_raw_fd(to)))
    };
    let mut plugin = match enclose() {
        Err(why) => {
            let _ = send(&mut to, b'E', &format!("this system can't fence it in ({why})"));
            return;
        }
        // SAFETY: the terminal checked the signature of this library, and
        // this process has nothing left to lose.
        Ok(()) => match unsafe { crate::load(Path::new(&format!("/proc/self/fd/{LIBRARY_FD}"))) } {
            Ok(plugin) => plugin,
            Err(why) => {
                let _ = send(&mut to, b'E', &why.to_string());
                return;
            }
        },
    };
    if send(&mut to, b'K', &plugin.id()).is_err() {
        return;
    }
    while let Ok((kind, text)) = receive(&mut from) {
        let action = match kind {
            b'C' => plugin.on_command(&text),
            b'O' => plugin.on_output(&text),
            _ => PluginAction::None,
        };
        let mut wire = encode_action(&action);
        if wire.len() > LONGEST {
            wire = encode_action(&PluginAction::None);
        }
        if send(&mut to, b'A', &wire).is_err() {
            return;
        }
    }
}

/// Give up everything a plugin has no use for. Can't be undone, also not by
/// the plugin.
fn enclose() -> io::Result<()> {
    // SAFETY: plain system calls with valid arguments.
    unsafe {
        check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0))?;
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        for (what, most) in [(libc::RLIMIT_CORE, 0), (libc::RLIMIT_AS, 2 << 30), (libc::RLIMIT_NOFILE, 64)] {
            check(libc::setrlimit(what, &libc::rlimit { rlim_cur: most, rlim_max: most }))?;
        }
    }
    fence_files()?;
    fence_calls()
}

#[repr(C)]
struct Ruleset {
    files: u64,
    network: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathRule {
    allowed: u64,
    parent: i32,
}

/// Landlock: only the system's libraries can be opened, and only to read.
fn fence_files() -> io::Result<()> {
    const EXECUTE: u64 = 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_FOLDER: u64 = 1 << 3;
    // SAFETY: the structures match the kernel's (linux/landlock.h), sizes
    // are passed along, and every descriptor is checked and closed.
    unsafe {
        let version = libc::syscall(libc::SYS_landlock_create_ruleset, 0usize, 0usize, 1);
        if version < 1 {
            return Err(io::Error::last_os_error());
        }
        // Later versions know more kinds of access.
        let kinds = match version {
            1 => 13,
            2 => 14,
            3 | 4 => 15,
            _ => 16,
        };
        let rules = Ruleset { files: (1 << kinds) - 1, network: if version >= 4 { 3 } else { 0 }, scoped: if version >= 6 { 3 } else { 0 } };
        let size = match version {
            1..=3 => 8usize,
            4 | 5 => 16,
            _ => 24,
        };
        let set = libc::syscall(libc::SYS_landlock_create_ruleset, &rules as *const Ruleset, size, 0) as libc::c_int;
        check(set)?;
        let set = OwnedFd::from_raw_fd(set);
        for (path, allowed) in [
            (c"/usr/lib", EXECUTE | READ_FILE | READ_FOLDER),
            (c"/usr/lib64", EXECUTE | READ_FILE | READ_FOLDER),
            (c"/lib", EXECUTE | READ_FILE | READ_FOLDER),
            (c"/lib64", EXECUTE | READ_FILE | READ_FOLDER),
            (c"/etc/ld.so.cache", READ_FILE),
        ] {
            let parent = libc::open(path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC);
            if parent < 0 {
                continue; // not every system has all of them
            }
            let parent = OwnedFd::from_raw_fd(parent);
            let rule = PathRule { allowed, parent: parent.as_raw_fd() };
            check(libc::syscall(libc::SYS_landlock_add_rule, set.as_raw_fd(), 1, &rule as *const PathRule, 0) as libc::c_int)?;
        }
        check(libc::syscall(libc::SYS_landlock_restrict_self, set.as_raw_fd(), 0) as libc::c_int)
    }
}

/// Seccomp: these calls and no others. Memory, reading, time and threads.
fn fence_calls() -> io::Result<()> {
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;
    #[cfg(target_arch = "x86_64")]
    const OLD: &[libc::c_long] = &[libc::SYS_open, libc::SYS_stat, libc::SYS_lstat, libc::SYS_access, libc::SYS_readlink, libc::SYS_poll];
    #[cfg(target_arch = "aarch64")]
    const OLD: &[libc::c_long] = &[];
    const ALLOWED: &[libc::c_long] = &[
        libc::SYS_read, libc::SYS_write, libc::SYS_readv, libc::SYS_writev, libc::SYS_pread64, libc::SYS_close, libc::SYS_lseek,
        libc::SYS_openat, libc::SYS_newfstatat, libc::SYS_fstat, libc::SYS_statx, libc::SYS_faccessat, libc::SYS_readlinkat, libc::SYS_getcwd,
        libc::SYS_mmap, libc::SYS_mprotect, libc::SYS_munmap, libc::SYS_mremap, libc::SYS_madvise, libc::SYS_brk,
        libc::SYS_futex, libc::SYS_set_robust_list, libc::SYS_rseq, libc::SYS_sched_yield, libc::SYS_sched_getaffinity, libc::SYS_ppoll,
        libc::SYS_clock_gettime, libc::SYS_clock_getres, libc::SYS_clock_nanosleep, libc::SYS_nanosleep, libc::SYS_gettimeofday,
        libc::SYS_getrandom, libc::SYS_getpid, libc::SYS_gettid, libc::SYS_getuid, libc::SYS_geteuid, libc::SYS_getgid, libc::SYS_getegid, libc::SYS_uname,
        libc::SYS_rt_sigaction, libc::SYS_rt_sigprocmask, libc::SYS_rt_sigreturn, libc::SYS_sigaltstack, libc::SYS_restart_syscall,
        libc::SYS_exit, libc::SYS_exit_group,
    ];
    const LOAD: u16 = 0x20;
    const EQUAL: u16 = 0x15;
    const ANY_BIT: u16 = 0x45;
    const ANSWER: u16 = 0x06;
    const ALLOW: u32 = 0x7fff_0000;
    const KILL: u32 = 0x8000_0000;
    let refuse = |errno: libc::c_int| 0x0005_0000 | errno as u32;
    let op = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
    let mut program = vec![op(LOAD, 0, 0, 4), op(EQUAL, 1, 0, ARCH), op(ANSWER, 0, 0, KILL), op(LOAD, 0, 0, 0)];
    for &call in ALLOWED.iter().chain(OLD) {
        program.push(op(EQUAL, 0, 1, call as u32));
        program.push(op(ANSWER, 0, 0, ALLOW));
    }
    // A thread, not a process. clone3 hides its flags behind a pointer, so
    // the C library is told to use the older call.
    program.push(op(EQUAL, 0, 1, libc::SYS_clone3 as u32));
    program.push(op(ANSWER, 0, 0, refuse(libc::ENOSYS)));
    program.push(op(EQUAL, 0, 3, libc::SYS_clone as u32));
    program.push(op(LOAD, 0, 0, 16));
    program.push(op(ANY_BIT, 0, 1, libc::CLONE_THREAD as u32));
    program.push(op(ANSWER, 0, 0, ALLOW));
    program.push(op(ANSWER, 0, 0, refuse(libc::EPERM)));
    let all = libc::sock_fprog { len: program.len() as u16, filter: program.as_mut_ptr() };
    // SAFETY: `all` points at a program that outlives the call.
    unsafe { check(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &all as *const libc::sock_fprog)) }
}
