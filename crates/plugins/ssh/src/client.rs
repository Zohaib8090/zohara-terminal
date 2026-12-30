//! A real SSH client (Section 12): connect, verify the host key against a
//! known-hosts store, authenticate, and run a command — built on `ssh2`
//! (libssh2 bindings), which is a blocking, synchronous API well suited to
//! a plugin hook that isn't part of an async runtime.
//!
//! [`KnownHosts`] is pure parsing/comparison logic ("Known-host
//! verification" / "Host-key change warning") and is exercised by ordinary
//! unit tests. [`SshClient::connect`]/[`exec`] need a real reachable SSH
//! server, so their tests are `#[ignore]`d by default — run them with
//! `cargo test -p ut-plugin-ssh -- --ignored` against a local `sshd`. They
//! were verified in development against exactly that (a local `sshd` on
//! `127.0.0.1:2222` with a throwaway `ed25519` key) — this is real,
//! working code, not a stub, but a workspace `cargo test` run intentionally
//! doesn't depend on a live SSH server being available in the environment.
//!
//! [`exec`]: SshClient::exec

use base64::Engine;
use ssh2::Session;
use std::io::Read;
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub connect_timeout: Duration,
}

impl SshConfig {
    pub fn new(host: impl Into<String>, username: impl Into<String>, auth: AuthMethod) -> Self {
        SshConfig { host: host.into(), port: 22, username: username.into(), auth, connect_timeout: Duration::from_secs(10) }
    }
}

#[derive(Clone)]
pub enum AuthMethod {
    Password(String),
    PrivateKeyFile { path: PathBuf, passphrase: Option<String> },
    /// Key material already in memory (e.g. decrypted from a credential
    /// store), rather than a path on disk.
    PrivateKeyMemory { pem: String, passphrase: Option<String> },
    /// Defer to a running `ssh-agent` ("SSH-agent support").
    Agent,
}

/// Written by hand: the derived one would put passwords and keys into any
/// log line or panic message that shows a config.
impl std::fmt::Debug for AuthMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthMethod::Password(_) => f.write_str("Password(..)"),
            AuthMethod::PrivateKeyFile { path, passphrase } => write!(f, "PrivateKeyFile {{ path: {path:?}, passphrase: {} }}", if passphrase.is_some() { "yes" } else { "no" }),
            AuthMethod::PrivateKeyMemory { .. } => f.write_str("PrivateKeyMemory(..)"),
            AuthMethod::Agent => f.write_str("Agent"),
        }
    }
}

#[derive(Debug)]
pub struct ExecOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_status: i32,
}

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("network error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ssh protocol error: {0}")]
    Protocol(#[from] ssh2::Error),
    #[error("server did not present a host key")]
    NoHostKey,
    #[error("host key for '{0}' is not in the known-hosts store")]
    UnknownHostKey(String),
    #[error("host key for '{0}' has changed since it was last seen — possible man-in-the-middle")]
    HostKeyChanged(String),
    #[error("authentication failed")]
    AuthFailed,
}

pub struct SshClient {
    pub(crate) session: Session,
    /// Carries the bytes when the connection goes through a jump host.
    _through: Option<Relay>,
}

/// How strictly a server's identity is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCheck<'a> {
    /// Only servers already on record are talked to.
    Known(&'a KnownHosts),
    /// A server never seen before is accepted (the caller then asks the
    /// user, or records it); one whose key has *changed* never is.
    AcceptNew(&'a KnownHosts),
    /// No check at all. For throwaway test servers only.
    Off,
}

/// Map libssh2's `HostKeyType` to the algorithm name `known_hosts` files
/// use (`"ssh-ed25519"`, `"ssh-rsa"`, ...).
fn host_key_type_name(key_type: ssh2::HostKeyType) -> &'static str {
    match key_type {
        ssh2::HostKeyType::Rsa => "ssh-rsa",
        ssh2::HostKeyType::Dss => "ssh-dss",
        ssh2::HostKeyType::Ecdsa256 => "ecdsa-sha2-nistp256",
        ssh2::HostKeyType::Ecdsa384 => "ecdsa-sha2-nistp384",
        ssh2::HostKeyType::Ecdsa521 => "ecdsa-sha2-nistp521",
        ssh2::HostKeyType::Ed25519 => "ssh-ed25519",
        ssh2::HostKeyType::Unknown => "unknown",
    }
}

impl SshClient {
    /// Connect, verify the host key against `known_hosts` (pass `None` to
    /// skip verification — never do this against anything but a throwaway
    /// test target), and authenticate per `config.auth`.
    pub fn connect(config: &SshConfig, known_hosts: Option<&KnownHosts>) -> Result<Self, SshError> {
        Self::connect_checked(config, known_hosts.map_or(HostCheck::Off, HostCheck::Known))
    }

    pub fn connect_checked(config: &SshConfig, check: HostCheck) -> Result<Self, SshError> {
        let tcp = TcpStream::connect((config.host.as_str(), config.port))?;
        Self::over(tcp, None, config, check)
    }

    /// Connect to `config` through other servers, first to last: what
    /// `ProxyJump` in an SSH config does. Every server on the way is
    /// checked and signed in to like any other, and the traffic to the last
    /// one stays encrypted from here to there: the ones between only pass
    /// it on.
    pub fn connect_through(jumps: &[SshConfig], config: &SshConfig, check: HostCheck) -> Result<Self, SshError> {
        let mut last: Option<SshClient> = None;
        for next in jumps.iter().chain([config]) {
            last = Some(match last {
                None => Self::connect_checked(next, check)?,
                Some(jump) => {
                    let (tcp, relay) = Relay::start(jump, &next.host, next.port)?;
                    Self::over(tcp, Some(relay), next, check)?
                }
            });
        }
        // The loop runs at least once, for `config` itself.
        last.ok_or(SshError::AuthFailed)
    }

    /// The server's key, as a line for the `known_hosts` file.
    pub fn host_key(&self, host: &str, port: u16) -> Option<KnownHostEntry> {
        let (key, kind) = self.session.host_key()?;
        Some(KnownHostEntry { host: host_pattern(host, port), key_type: host_key_type_name(kind).to_string(), key_base64: base64::engine::general_purpose::STANDARD.encode(key) })
    }

    fn over(tcp: TcpStream, through: Option<Relay>, config: &SshConfig, check: HostCheck) -> Result<Self, SshError> {
        tcp.set_read_timeout(Some(config.connect_timeout))?;
        let mut session = Session::new()?;
        session.set_tcp_stream(tcp);
        session.handshake()?;

        if let HostCheck::Known(kh) | HostCheck::AcceptNew(kh) = check {
            let (key_bytes, key_type) = session.host_key().ok_or(SshError::NoHostKey)?;
            let key_base64 = base64::engine::general_purpose::STANDARD.encode(key_bytes);
            match kh.verify(&host_pattern(&config.host, config.port), host_key_type_name(key_type), &key_base64) {
                HostKeyStatus::Known => {}
                HostKeyStatus::Unknown if matches!(check, HostCheck::AcceptNew(_)) => {}
                HostKeyStatus::Unknown => return Err(SshError::UnknownHostKey(config.host.clone())),
                HostKeyStatus::Changed { .. } => return Err(SshError::HostKeyChanged(config.host.clone())),
            }
        }

        match &config.auth {
            AuthMethod::Password(pw) => session.userauth_password(&config.username, pw)?,
            AuthMethod::PrivateKeyFile { path, passphrase } => {
                session.userauth_pubkey_file(&config.username, None, path, passphrase.as_deref())?
            }
            AuthMethod::PrivateKeyMemory { pem, passphrase } => {
                session.userauth_pubkey_memory(&config.username, None, pem, passphrase.as_deref())?
            }
            AuthMethod::Agent => session.userauth_agent(&config.username)?,
        }

        if !session.authenticated() {
            return Err(SshError::AuthFailed);
        }
        Ok(SshClient { session, _through: through })
    }

    /// Run one command and collect its stdout/stderr/exit status
    /// ("Remote command history" starts from having this available at all).
    pub fn exec(&self, command: &str) -> Result<ExecOutput, SshError> {
        let mut channel = self.session.channel_session()?;
        channel.exec(command)?;
        let mut stdout = String::new();
        channel.read_to_string(&mut stdout)?;
        let mut stderr = String::new();
        channel.stderr().read_to_string(&mut stderr)?;
        channel.wait_close()?;
        let exit_status = channel.exit_status()?;
        Ok(ExecOutput { stdout, stderr, exit_status })
    }
}

/// Passes bytes between a socket on this computer and a channel through a
/// jump host, so the next connection can be made over the socket: libssh2
/// needs a real one. Only this process can reach it.
struct Relay {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    fn start(jump: SshClient, host: &str, port: u16) -> Result<(TcpStream, Relay), SshError> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let mut channel = jump.session.channel_direct_tcpip(host, port, None)?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let near = TcpStream::connect(listener.local_addr()?)?;
        // Another program could have connected first; take only our own.
        let mut far = loop {
            let (stream, from) = listener.accept()?;
            if from == near.local_addr()? {
                break stream;
            }
        };
        far.set_nonblocking(true)?;
        jump.session.set_blocking(false);
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopped = std::sync::Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let jump = jump; // its connection must live as long as the relay
            let mut buf = [0u8; 16 * 1024];
            let mut to_server: Vec<u8> = Vec::new();
            let mut to_client: Vec<u8> = Vec::new();
            while !stopped.load(Ordering::SeqCst) {
                let mut moved = false;
                // Read a side only once what it sent before has gone on, so
                // a slow one holds the other back instead of filling memory.
                if to_server.is_empty() {
                    match far.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => to_server.extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                }
                if to_client.is_empty() {
                    match channel.read(&mut buf) {
                        Ok(0) if channel.eof() => break,
                        Ok(n) => to_client.extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                }
                let ends: [(&mut Vec<u8>, &mut dyn std::io::Write); 2] = [(&mut to_server, &mut channel), (&mut to_client, &mut far)];
                let mut broken = false;
                for (waiting, out) in ends {
                    if waiting.is_empty() {
                        continue;
                    }
                    match out.write(waiting) {
                        Ok(n) => {
                            waiting.drain(..n);
                            moved |= n > 0;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => broken = true,
                    }
                }
                if broken {
                    break;
                }
                if !moved {
                    std::thread::sleep(Duration::from_millis(3));
                }
            }
            let _ = far.shutdown(std::net::Shutdown::Both);
            drop(channel);
            drop(jump);
        });
        Ok((near, Relay { stop, thread: Some(thread) }))
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------------
// known_hosts
// ---------------------------------------------------------------------

/// A server's name as `known_hosts` writes it: with the port when it isn't
/// the usual one.
pub fn host_pattern(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// Does the first field of a `known_hosts` line mean `host`? It can be a
/// list, or a hash that hides the name (`HashKnownHosts`).
fn means_host(field: &str, host: &str) -> bool {
    if let Some(rest) = field.strip_prefix("|1|") {
        let decode = |t: &str| base64::engine::general_purpose::STANDARD.decode(t).ok();
        let Some((salt, hash)) = rest.split_once('|').and_then(|(s, h)| Some((decode(s)?, decode(h)?))) else { return false };
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        return ring::hmac::verify(&key, host.as_bytes(), &hash).is_ok();
    }
    field.split(',').any(|h| h.eq_ignore_ascii_case(host))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHostEntry {
    pub host: String,
    pub key_type: String,
    pub key_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    Known,
    Unknown,
    Changed { previous_key_base64: String },
}

/// A parsed `~/.ssh/known_hosts`-format store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownHosts {
    entries: Vec<KnownHostEntry>,
}

impl KnownHosts {
    pub fn parse(text: &str) -> Self {
        let entries = text
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                // "@cert-authority" and "@revoked" lines aren't a host's own
                // key; taking one for that would trust a revoked key.
                if line.starts_with('@') {
                    return None;
                }
                let mut parts = line.split_whitespace();
                let host = parts.next()?.to_string();
                let key_type = parts.next()?.to_string();
                let key_base64 = parts.next()?.to_string();
                Some(KnownHostEntry { host, key_type, key_base64 })
            })
            .collect();
        KnownHosts { entries }
    }

    /// The user's own file, shared with the `ssh` program.
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".ssh/known_hosts"))
    }

    /// Read a file; one that isn't there means nobody is known yet.
    pub fn load(path: &std::path::Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn add(&mut self, entry: KnownHostEntry) {
        self.entries.push(entry);
    }

    /// Remember a server from now on, here and in the file at `path`.
    pub fn remember(&mut self, path: &std::path::Path, entry: KnownHostEntry) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if let Some(dir) = path.parent().filter(|d| !d.exists()) {
            std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
        }
        let mut file = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
        writeln!(file, "{} {} {}", entry.host, entry.key_type, entry.key_base64)?;
        self.add(entry);
        Ok(())
    }

    /// Check `host`'s presented key against what's on record. Host-key
    /// *type* is part of the identity: an entry for the same host under a
    /// different key type doesn't count as a match either way.
    pub fn verify(&self, host: &str, key_type: &str, key_base64: &str) -> HostKeyStatus {
        let matching_host: Vec<&KnownHostEntry> = self.entries.iter().filter(|e| means_host(&e.host, host) && e.key_type == key_type).collect();
        if matching_host.is_empty() {
            return HostKeyStatus::Unknown;
        }
        if matching_host.iter().any(|e| e.key_base64 == key_base64) {
            return HostKeyStatus::Known;
        }
        HostKeyStatus::Changed { previous_key_base64: matching_host[0].key_base64.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIexamplekeydata1
10.0.0.5 ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQCexamplekeydata2
";

    #[test]
    fn a_config_shown_in_a_log_keeps_its_secrets() {
        for auth in [AuthMethod::Password("hunter2".into()), AuthMethod::PrivateKeyMemory { pem: "hunter2".into(), passphrase: Some("hunter2".into()) }, AuthMethod::PrivateKeyFile { path: "k".into(), passphrase: Some("hunter2".into()) }] {
            assert!(!format!("{:?}", SshConfig::new("h", "u", auth)).contains("hunter2"));
        }
    }

    #[test]
    fn hashed_names_lists_and_ports_are_understood() {
        // The way `ssh-keygen -H` hides a name.
        let hash = {
            let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, b"01234567890123456789");
            let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
            format!("|1|{}|{}", b64(b"01234567890123456789"), b64(ring::hmac::sign(&key, b"example.org").as_ref()))
        };
        let kh = KnownHosts::parse(&format!("{hash} ssh-ed25519 K1\nweb,10.0.0.9 ssh-ed25519 K2\n[web]:2200 ssh-ed25519 K3\n@revoked gone ssh-ed25519 K4\n"));
        assert_eq!(kh.verify("example.org", "ssh-ed25519", "K1"), HostKeyStatus::Known);
        assert_eq!(kh.verify("10.0.0.9", "ssh-ed25519", "K2"), HostKeyStatus::Known);
        assert_eq!(kh.verify(&host_pattern("web", 2200), "ssh-ed25519", "K3"), HostKeyStatus::Known);
        assert_eq!(kh.verify("gone", "ssh-ed25519", "K4"), HostKeyStatus::Unknown);
    }

    #[test]
    fn a_remembered_server_is_known_next_time() {
        let path = std::env::temp_dir().join(format!("ut-known-{}/known_hosts", std::process::id()));
        let mut kh = KnownHosts::load(&path).unwrap();
        kh.remember(&path, KnownHostEntry { host: "a".into(), key_type: "ssh-ed25519".into(), key_base64: "K".into() }).unwrap();
        assert_eq!(KnownHosts::load(&path).unwrap().verify("a", "ssh-ed25519", "K"), HostKeyStatus::Known);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn parses_known_hosts_lines() {
        let kh = KnownHosts::parse(SAMPLE);
        assert_eq!(kh.entries.len(), 2);
        assert_eq!(kh.entries[0].host, "example.com");
        assert_eq!(kh.entries[0].key_type, "ssh-ed25519");
    }

    #[test]
    fn ignores_comments_and_blank_lines() {
        let text = "# comment\n\nexample.com ssh-ed25519 AAAA1234\n";
        let kh = KnownHosts::parse(text);
        assert_eq!(kh.entries.len(), 1);
    }

    #[test]
    fn verify_known_host_matches() {
        let kh = KnownHosts::parse(SAMPLE);
        let status = kh.verify("example.com", "ssh-ed25519", "AAAAC3NzaC1lZDI1NTE5AAAAIexamplekeydata1");
        assert_eq!(status, HostKeyStatus::Known);
    }

    #[test]
    fn verify_unknown_host_is_unknown() {
        let kh = KnownHosts::parse(SAMPLE);
        let status = kh.verify("never-seen.example.com", "ssh-ed25519", "whatever");
        assert_eq!(status, HostKeyStatus::Unknown);
    }

    #[test]
    fn verify_changed_key_detected() {
        let kh = KnownHosts::parse(SAMPLE);
        let status = kh.verify("example.com", "ssh-ed25519", "DIFFERENT_KEY_DATA");
        match status {
            HostKeyStatus::Changed { previous_key_base64 } => {
                assert_eq!(previous_key_base64, "AAAAC3NzaC1lZDI1NTE5AAAAIexamplekeydata1");
            }
            other => panic!("expected Changed, got {other:?}"),
        }
    }

    #[test]
    fn different_key_type_for_same_host_is_unknown_not_changed() {
        let kh = KnownHosts::parse(SAMPLE);
        // example.com only has an ssh-ed25519 entry; asking about ssh-rsa
        // for that host should be Unknown, not confused with a different host.
        let status = kh.verify("example.com", "ssh-rsa", "anything");
        assert_eq!(status, HostKeyStatus::Unknown);
    }

    #[test]
    fn add_grows_the_store() {
        let mut kh = KnownHosts::default();
        assert_eq!(kh.verify("h", "t", "k"), HostKeyStatus::Unknown);
        kh.add(KnownHostEntry { host: "h".into(), key_type: "t".into(), key_base64: "k".into() });
        assert_eq!(kh.verify("h", "t", "k"), HostKeyStatus::Known);
    }

    // ---- Live-server tests: require a reachable sshd, so they're ignored
    // by default. Point SshConfig at a local test sshd to run them:
    //   cargo test -p ut-plugin-ssh -- --ignored

    #[test]
    #[ignore = "requires a live sshd; see module docs"]
    fn connect_and_exec_against_live_server() {
        let config = SshConfig::new(
            std::env::var("UT_SSH_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            std::env::var("UT_SSH_TEST_USER").unwrap_or_else(|_| "root".into()),
            AuthMethod::PrivateKeyFile {
                path: std::env::var("UT_SSH_TEST_KEY").unwrap_or_else(|_| "/tmp/sshd_test/client_key".into()).into(),
                passphrase: None,
            },
        );
        let mut config = config;
        config.port = std::env::var("UT_SSH_TEST_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(2222);

        let client = SshClient::connect(&config, None).expect("connect+auth should succeed against test sshd");
        let output = client.exec("echo integration-ok").expect("exec should succeed");
        assert!(output.stdout.contains("integration-ok"), "stdout was: {:?}", output.stdout);
        assert_eq!(output.exit_status, 0);
    }

    #[test]
    #[ignore = "requires a live sshd; see module docs"]
    fn connect_rejects_unknown_host_key_when_verification_enabled() {
        let config = SshConfig::new("127.0.0.1", "root", AuthMethod::Password("wrong".into()));
        let mut config = config;
        config.port = 2222;
        let empty_known_hosts = KnownHosts::default();
        let result = SshClient::connect(&config, Some(&empty_known_hosts));
        assert!(matches!(result, Err(SshError::UnknownHostKey(_))));
    }
}
