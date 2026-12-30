//! The history file.
//!
//! One command per line, fields separated by tabs, so it can be read and
//! edited with ordinary tools: time, exit status (or `-`), flags (`f` for
//! favourite), folder, profile, command. The file is only readable by its
//! owner. Three rules hold for everything written:
//!
//! - commands marked private (started with a space, or run in a private
//!   tab) are never written;
//! - anything that looks like a password or token is taken out first
//!   (`ut-secrets`);
//! - with a passphrase set, the whole file is encrypted.
//!
//! Several windows can share the file: plain entries are appended, and the
//! encrypted form is merged with what's on disk before it's written.

use crate::{History, HistoryEntry};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use ut_secrets::vault::{is_vault, Vault, VaultError};

/// The most entries kept on disk.
const LIMIT: usize = 20_000;

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn to_line(e: &HistoryEntry) -> String {
    let exit = e.exit_status.map(|s| s.to_string()).unwrap_or_else(|| "-".into());
    let flags = if e.favorite { "f" } else { "-" };
    let command = ut_secrets::redact(&e.command);
    format!("{}\t{exit}\t{flags}\t{}\t{}\t{}\n", e.timestamp, escape(&e.directory), escape(&e.profile), escape(&command))
}

fn from_line(line: &str) -> Option<HistoryEntry> {
    let mut f = line.splitn(6, '\t');
    let timestamp = f.next()?.parse().ok()?;
    let exit_status = f.next()?.parse().ok();
    let favorite = f.next()?.contains('f');
    let (directory, profile) = (unescape(f.next()?), unescape(f.next()?));
    let command = unescape(f.next()?);
    Some(HistoryEntry { command, directory, profile, timestamp, exit_status, favorite, private: false })
}

fn to_text(entries: &[HistoryEntry]) -> String {
    let skip = entries.len().saturating_sub(LIMIT);
    entries.iter().enumerate().filter(|(i, e)| (*i >= skip || e.favorite) && !e.private).map(|(_, e)| to_line(e)).collect()
}

/// Write `data` to `path` in one step, readable by the owner only.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let next = path.with_extension(format!("new{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&next)?;
    file.write_all(data)?;
    file.sync_all()?;
    std::fs::rename(&next, path)
}

#[allow(clippy::large_enum_variant)] // made once and taken apart at once
pub enum Opened {
    Ready(Store),
    /// The file is encrypted: call [`Store::unlock`] with the passphrase.
    Locked(PathBuf),
}

/// The history together with its file.
pub struct Store {
    path: PathBuf,
    pub history: History,
    vault: Option<Vault>,
}

impl Store {
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Opened> {
        let path = path.into();
        let data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        if is_vault(&data) {
            return Ok(Opened::Locked(path));
        }
        Ok(Opened::Ready(Store { path, history: parse(&data), vault: None }))
    }

    pub fn unlock(path: impl Into<PathBuf>, passphrase: &str) -> Result<Store, String> {
        let path = path.into();
        let data = std::fs::read(&path).map_err(|e| e.to_string())?;
        let (vault, content) = Vault::open(passphrase, &data).map_err(|e| e.to_string())?;
        Ok(Store { path, history: parse(&content), vault: Some(vault) })
    }

    pub fn is_encrypted(&self) -> bool {
        self.vault.is_some()
    }

    /// Add a finished command, in memory and on disk.
    pub fn add(&mut self, entry: HistoryEntry) -> io::Result<()> {
        let private = entry.private;
        let line = to_line(&entry);
        self.history.push(entry);
        if private {
            return Ok(());
        }
        if self.vault.is_some() {
            return self.save();
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(&self.path)?.write_all(line.as_bytes())
    }

    /// Write everything again, for changes other than one more command.
    pub fn rewrite(&self) -> io::Result<()> {
        self.write(self.history.all())
    }

    /// Take in what other windows added since this one read the file. Do
    /// this before writing the file whole.
    fn refresh(&mut self) {
        let Ok(data) = std::fs::read(&self.path) else { return };
        let content = match &self.vault {
            Some(vault) => vault.unseal(&data).ok(),
            None => (!is_vault(&data)).then_some(data),
        };
        let Some(content) = content else { return };
        let mine: std::collections::HashSet<(u64, String)> = self.history.all().iter().map(|e| (e.timestamp, ut_secrets::redact(&e.command))).collect();
        for e in parse(&content).all() {
            if !mine.contains(&(e.timestamp, e.command.clone())) {
                self.history.push(e.clone());
            }
        }
        self.history.entries.sort_by_key(|e| e.timestamp);
    }

    fn save(&mut self) -> io::Result<()> {
        self.refresh();
        self.rewrite()
    }

    /// Delete every use of a command.
    pub fn forget(&mut self, command: &str) -> io::Result<()> {
        self.refresh();
        self.history.clear_where(|e| e.command == command);
        self.rewrite()
    }

    /// Keep a command among the saved ones, or no longer.
    pub fn star(&mut self, command: &str, on: bool) -> io::Result<()> {
        self.refresh();
        self.history.set_favorite(command, on);
        self.rewrite()
    }

    fn write(&self, entries: &[HistoryEntry]) -> io::Result<()> {
        let text = to_text(entries);
        match &self.vault {
            Some(vault) => write_private(&self.path, &vault.seal(text.as_bytes()).map_err(other)?),
            None => write_private(&self.path, text.as_bytes()),
        }
    }

    /// Encrypt the file from now on, or change its passphrase.
    pub fn encrypt(&mut self, passphrase: &str) -> io::Result<()> {
        self.refresh();
        self.vault = Some(Vault::create(passphrase).map_err(other)?);
        self.rewrite()
    }

    /// Go back to a plain file.
    pub fn decrypt(&mut self) -> io::Result<()> {
        self.refresh();
        self.vault = None;
        self.rewrite()
    }

    /// Forget everything, on disk too.
    pub fn clear(&mut self) -> io::Result<()> {
        self.history.clear_all();
        self.rewrite()
    }

    /// Take in commands from Bash's, Zsh's or Fish's own history file.
    /// Returns how many were new.
    pub fn import(&mut self, text: &str) -> io::Result<usize> {
        let known: std::collections::HashSet<String> = self.history.all().iter().map(|e| e.command.clone()).collect();
        let mut added = 0;
        for (timestamp, command) in parse_shell_history(text) {
            if !known.contains(&command) {
                let mut e = HistoryEntry::now(command, "", "imported");
                e.timestamp = timestamp;
                self.history.push(e);
                added += 1;
            }
        }
        self.history.entries.sort_by_key(|e| e.timestamp);
        self.rewrite()?;
        Ok(added)
    }
}

fn other(e: VaultError) -> io::Error {
    io::Error::other(e)
}

fn parse(data: &[u8]) -> History {
    let mut h = History::new();
    for e in String::from_utf8_lossy(data).lines().filter_map(from_line) {
        h.push(e);
    }
    h
}

/// Read a shell's history file: Bash (with or without `#time` lines), Zsh
/// (`: time:0;command`) and Fish (`- cmd: ...` with `when:`).
pub fn parse_shell_history(text: &str) -> Vec<(u64, String)> {
    let mut out: Vec<(u64, String)> = Vec::new();
    let mut when = 0;
    for line in text.lines() {
        if let Some(cmd) = line.strip_prefix("- cmd: ") {
            out.push((0, unescape(cmd)));
        } else if let Some(t) = line.strip_prefix("  when: ") {
            if let Some(last) = out.last_mut() {
                last.0 = t.trim().parse().unwrap_or(0);
            }
        } else if line.starts_with("  paths:") || line.starts_with("    - ") {
        } else if let Some((meta, cmd)) = line.strip_prefix(": ").and_then(|l| l.split_once(';')) {
            let t = meta.split(':').next().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
            out.push((t, cmd.to_string()));
        } else if let Some(t) = line.strip_prefix('#').and_then(|t| t.parse::<u64>().ok()) {
            when = t;
        } else if !line.trim().is_empty() {
            out.push((std::mem::take(&mut when), line.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn path(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ut-history-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn ready(p: &Path) -> Store {
        match Store::open(p).unwrap() {
            Opened::Ready(s) => s,
            Opened::Locked(_) => panic!("locked"),
        }
    }

    fn entry(command: &str) -> HistoryEntry {
        HistoryEntry::now(command, "/tmp/a\tb", "default")
    }

    #[test]
    fn commands_come_back_after_a_restart() {
        let p = path("back");
        let mut s = ready(&p);
        let mut e = entry("printf 'a\\n\tb'\necho two");
        e.exit_status = Some(3);
        s.add(e.clone()).unwrap();
        assert_eq!(ready(&p).history.all(), [e]);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn private_commands_and_secrets_never_reach_the_disk() {
        let p = path("private");
        let mut s = ready(&p);
        s.add(HistoryEntry { private: true, ..entry("very private") }).unwrap();
        s.add(entry("login --password hunter2")).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("very private") && !text.contains("hunter2"));
        assert!(text.contains("[hidden]"));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn an_encrypted_file_needs_its_passphrase_and_merges_windows() {
        let p = path("locked");
        let mut a = ready(&p);
        a.add(entry("first")).unwrap();
        a.encrypt("pass").unwrap();
        assert!(!std::fs::read(&p).unwrap().windows(5).any(|w| w == b"first"));
        assert!(matches!(Store::open(&p).unwrap(), Opened::Locked(_)));
        assert!(Store::unlock(&p, "nope").is_err());
        let mut b = Store::unlock(&p, "pass").unwrap();
        a.add(entry("from a")).unwrap();
        b.add(entry("from b")).unwrap();
        let all: Vec<String> = Store::unlock(&p, "pass").unwrap().history.all().iter().map(|e| e.command.clone()).collect();
        assert!(all.contains(&"from a".to_string()) && all.contains(&"from b".to_string()) && all.len() == 3);
        b.decrypt().unwrap();
        assert!(matches!(Store::open(&p).unwrap(), Opened::Ready(_)));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn reads_other_shells_history() {
        assert_eq!(parse_shell_history("ls\n#1700000000\nmake\n"), [(0, "ls".into()), (1700000000, "make".into())]);
        assert_eq!(parse_shell_history(": 1700000000:0;git status\n"), [(1700000000, "git status".to_string())]);
        assert_eq!(parse_shell_history("- cmd: cd /tmp\n  when: 5\n  paths:\n    - /tmp\n"), [(5, "cd /tmp".to_string())]);
    }

    #[test]
    fn two_windows_dont_lose_each_others_commands() {
        let path = std::env::temp_dir().join(format!("ut-history-two-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let open = || match Store::open(&path).unwrap() {
            Opened::Ready(s) => s,
            Opened::Locked(_) => panic!("locked"),
        };
        let entry = |command: &str, timestamp| HistoryEntry { command: command.into(), timestamp, ..HistoryEntry::now("", "/", "default") };
        let (mut a, mut b) = (open(), open());
        a.add(entry("one", 1)).unwrap();
        b.add(entry("two", 2)).unwrap();
        a.star("one", true).unwrap();
        b.forget("one").unwrap();
        let left: Vec<String> = open().history.all().iter().map(|e| e.command.clone()).collect();
        assert_eq!(left, ["two"]);
        std::fs::remove_file(&path).unwrap();
    }
}
