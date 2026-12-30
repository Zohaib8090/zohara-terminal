//! A session kept by the real `zohara` program: started in one terminal,
//! left, and found again from another.

use std::process::Command;
use std::time::{Duration, Instant};
use ut_pty::{Pty, PtySize};

const ZOHARA: &str = env!("CARGO_BIN_EXE_zohara");

struct Client {
    pty: Pty,
    seen: String,
}

impl Client {
    fn new(runtime: &str, args: &[&str]) -> Client {
        let env = [("XDG_RUNTIME_DIR", runtime), ("SHELL", "/bin/sh"), ("XDG_DATA_HOME", runtime), ("PS1", "$ ")];
        let pty = Pty::spawn(ZOHARA, args, PtySize::new(70, 20), None, &env).unwrap();
        // SAFETY: a plain fcntl on the terminal's own descriptor.
        unsafe { libc::fcntl(pty.master_fd(), libc::F_SETFL, libc::O_RDWR | libc::O_NONBLOCK) };
        Client { pty, seen: String::new() }
    }

    fn wait(&mut self, text: &str) {
        let start = Instant::now();
        let mut buf = [0u8; 4096];
        while !self.seen.contains(text) {
            match self.pty.read(&mut buf) {
                Ok(n) if n > 0 => self.seen.push_str(&String::from_utf8_lossy(&buf[..n])),
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
            assert!(start.elapsed() < Duration::from_secs(15), "no {text:?} in {:?}", self.seen);
        }
    }
}

#[test]
fn a_session_outlives_its_terminal() {
    let dir = std::env::temp_dir().join(format!("ut-cli-sessions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let runtime = dir.to_str().unwrap();
    let mut first = Client::new(runtime, &["session", "new", "work"]);
    first.wait("$ ");
    first.pty.write(b"KEPT=yes; echo size $(stty size)\r").unwrap();
    first.wait("size 20 70");
    first.pty.write(&[0x1d]).unwrap();
    first.wait("Left \"work\" running");

    let list = Command::new(ZOHARA).args(["session", "list", "--json"]).env("XDG_RUNTIME_DIR", runtime).output().unwrap();
    assert!(String::from_utf8_lossy(&list.stdout).contains("\"name\":\"work\""));

    let mut second = Client::new(runtime, &["session", "attach", "work"]);
    second.wait("size 20 70"); // the screen from before
    second.pty.write(b"echo still-$KEPT\r").unwrap();
    second.wait("still-yes");
    second.pty.write(b"exit\r").unwrap();
    second.wait("\"work\" has ended.");

    let _ = std::fs::remove_dir_all(&dir);
}
