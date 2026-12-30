//! The other end of the socket: finding, starting and talking to the
//! daemon, and attaching this terminal to one of its sessions.

use crate::{serve, Daemon, Request, Response, SessionInfo, Start};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and can't fail.
    unsafe { libc::getuid() }
}

/// Was the other end of this connection opened by the same user?
pub fn same_user(stream: &UnixStream) -> bool {
    let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes and `len` says how big
    // `cred` is.
    let ok = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, std::ptr::addr_of_mut!(cred).cast(), &mut len) };
    ok == 0 && cred.uid == uid()
}

/// Where the socket is: the user's runtime folder, which only they can
/// open, or a folder of the same kind made in the temporary one.
pub fn socket_path() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_dir());
    match runtime {
        Some(dir) => dir.join("zohara-terminal/sessions.sock"),
        None => std::env::temp_dir().join(format!("zohara-terminal-{}/sessions.sock", uid())),
    }
}

/// Make the socket's folder, or make sure an existing one is really ours:
/// anyone can create a name in the shared temporary folder first.
fn private_folder(dir: &Path) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != uid() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} belongs to someone else", dir.display())));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Run the daemon on `path`. With `end_when_idle` the
/// whole process ends once the last session has been over for a while.
/// Fails if one is running.
pub fn run(path: &Path, end_when_idle: bool) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        private_folder(dir)?;
    }
    if UnixStream::connect(path).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AddrInUse, "already running"));
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let daemon = Arc::new(Daemon::new());
    if end_when_idle {
        let (daemon, path) = (Arc::clone(&daemon), path.to_path_buf());
        std::thread::spawn(move || {
            let mut idle = 0;
            while idle < 10 {
                std::thread::sleep(Duration::from_secs(1));
                idle = if daemon.list().iter().any(|s| s.alive) { 0 } else { idle + 1 };
            }
            let _ = std::fs::remove_file(&path);
            std::process::exit(0);
        });
    }
    serve(daemon, listener)
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    if !same_user(&stream) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the sessions belong to someone else"));
    }
    Ok(stream)
}

fn send(path: &Path, request: &Request) -> io::Result<(Response, BufReader<UnixStream>)> {
    let mut stream = connect(path)?;
    let mut line = serde_json::to_string(request).map_err(io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut reader = BufReader::new(stream);
    let mut answer = String::new();
    reader.read_line(&mut answer)?;
    let response = serde_json::from_str(answer.trim()).map_err(io::Error::other)?;
    match response {
        Response::Error { message } => Err(io::Error::other(message)),
        r => Ok((r, reader)),
    }
}

/// Ask for something that has a plain answer.
pub fn request(path: &Path, request: &Request) -> io::Result<Response> {
    send(path, request).map(|(r, _)| r)
}

/// The kept sessions; empty when no daemon is running.
pub fn list(path: &Path) -> Vec<SessionInfo> {
    match request(path, &Request::List) {
        Ok(Response::Sessions { mut sessions }) => {
            sessions.retain(|s| s.alive);
            sessions.sort_by(|a, b| a.name.cmp(&b.name));
            sessions
        }
        _ => Vec::new(),
    }
}

/// Start the daemon with `program args…` if it isn't running, detached
/// from this terminal, and wait until it answers.
pub fn ensure_running(path: &Path, program: &Path, args: &[&str]) -> io::Result<()> {
    if connect(path).is_ok() {
        return Ok(());
    }
    use std::os::unix::process::CommandExt;
    let null = std::process::Stdio::null;
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(null()).stdout(null()).stderr(null()).current_dir("/");
    // SAFETY: setsid is async-signal-safe, which is all that's allowed
    // between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    command.spawn()?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if connect(path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "the session keeper did not start"))
}

/// A new session's shell, with the marks the app reads.
pub fn shell_start() -> Start {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let launch = ut_shell::launch(&shell, &ut_shell::default_dir()).unwrap_or_default();
    let folder = std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned());
    Start { program: shell, args: launch.args, env: launch.env, folder }
}

/// Puts the terminal back the way it was, also after an error.
struct Raw(libc::termios);

impl Raw {
    fn new() -> io::Result<Raw> {
        // SAFETY: tcgetattr fills `t`, which is only used if it succeeded.
        unsafe {
            let mut t = std::mem::zeroed::<libc::termios>();
            if libc::tcgetattr(0, &mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            let before = t;
            libc::cfmakeraw(&mut t);
            if libc::tcsetattr(0, libc::TCSANOW, &t) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Raw(before))
        }
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: restores settings read earlier from the same descriptor.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.0) };
    }
}

fn window_size() -> Option<(u16, u16)> {
    // SAFETY: TIOCGWINSZ fills a winsize we own.
    let size = unsafe {
        let mut w = std::mem::zeroed::<libc::winsize>();
        (libc::ioctl(1, libc::TIOCGWINSZ, &mut w) == 0).then_some(w)?
    };
    (size.ws_col > 0 && size.ws_row > 0).then_some((size.ws_col, size.ws_row))
}

/// The key that leaves a session running and returns: Ctrl+].
pub const DETACH: u8 = 0x1d;

/// How an attachment ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Detached,
    /// The session's program is over.
    Finished,
}

/// Connect this terminal to session `name` until it ends or the user
/// presses [`DETACH`].
pub fn attach(path: &Path, name: &str) -> io::Result<End> {
    let (response, reader) = send(path, &Request::Attach { name: name.to_string() })?;
    let Response::Attached { snapshot } = response else { return Err(io::Error::other("unexpected answer")) };
    let raw = Raw::new()?;
    let mut out = io::stdout();
    write!(out, "\x1b[2J\x1b[H{}", snapshot.trim_end().replace('\n', "\r\n"))?;
    out.flush()?;

    let done = Arc::new(AtomicBool::new(false));
    // Keep the session as big as this window. The first time, one row less
    // comes first: the change makes full-screen programs draw themselves.
    let resizer = {
        let (path, name, done) = (path.to_path_buf(), name.to_string(), Arc::clone(&done));
        std::thread::spawn(move || {
            let mut last = None;
            while !done.load(Ordering::SeqCst) {
                let now = window_size();
                if let Some((cols, rows)) = now.filter(|_| now != last) {
                    if last.is_none() {
                        let _ = request(&path, &Request::Resize { name: name.clone(), cols, rows: rows.saturating_sub(1).max(1) });
                    }
                    let _ = request(&path, &Request::Resize { name: name.clone(), cols, rows });
                    last = now;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    let mut input = reader.get_ref().try_clone()?;
    let printer = {
        let mut reader = reader;
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut out = io::stdout();
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if out.write_all(&buf[..n]).and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
            done.store(true, Ordering::SeqCst);
        })
    };

    let mut end = End::Finished;
    let mut buf = [0u8; 4096];
    while !done.load(Ordering::SeqCst) {
        let mut fd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd; the timeout lets `done` be noticed.
        if unsafe { libc::poll(&mut fd, 1, 100) } <= 0 {
            continue;
        }
        let n = io::stdin().read(&mut buf)?;
        let detach = buf[..n].iter().position(|&b| b == DETACH);
        if input.write_all(&buf[..detach.unwrap_or(n)]).is_err() {
            break;
        }
        if n == 0 || detach.is_some() {
            end = End::Detached;
            break;
        }
    }
    done.store(true, Ordering::SeqCst);
    let _ = input.shutdown(std::net::Shutdown::Both);
    let _ = printer.join();
    let _ = resizer.join();
    drop(raw);
    // Leave no mode of the session's program behind.
    print!("\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?25h\x1b[0m\r\n");
    io::stdout().flush()?;
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ut-daemon-{tag}-{}", std::process::id()))
    }

    #[test]
    fn only_the_user_can_open_the_socket() {
        let d = dir("private");
        let path = d.join("s.sock");
        let p = path.clone();
        std::thread::spawn(move || run(&p, false));
        let start = Instant::now();
        while connect(&path).is_err() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&d), mode(&path)), (0o700, 0o600));
        assert!(run(&path, false).is_err(), "a second one doesn't take over");

        let start = Start { program: "/bin/sh".into(), args: vec!["-c".into(), "exec sleep 30".into()], ..Default::default() };
        let r = request(&path, &Request::Create { name: "a".into(), cols: 80, rows: 24, start: Some(start) });
        assert!(matches!(r, Ok(Response::Ok)));
        assert_eq!(list(&path).iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(request(&path, &Request::Close { name: "a".into() }).is_ok());
        assert!(list(&path).is_empty());
        assert!(request(&path, &Request::Close { name: "a".into() }).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_daemon_means_no_sessions() {
        assert!(list(&dir("none").join("s.sock")).is_empty());
    }
}
