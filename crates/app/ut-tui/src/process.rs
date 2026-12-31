//! What is running in a pane, read from `/proc`: used for the labels that
//! say "root", "remote" or "container", for the safety check's context,
//! and for asking before a tab with a running program is closed.

use std::path::Path;
use ut_safety::{Privilege, PrivilegeContext};

fn arguments(pid: i32) -> Vec<String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// The program's name, without its folder.
pub fn name(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
}

pub fn folder(pid: i32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok().map(|p| p.to_string_lossy().into_owned())
}

/// Programs you write to in words: assistants and editors. What's typed
/// there is no command, even when it reads like one.
pub fn takes_words(pid: Option<i32>) -> bool {
    const NAMES: [&str; 14] = ["claude", "codex", "gemini", "opencode", "aider", "goose", "vi", "vim", "nvim", "nano", "micro", "hx", "helix", "emacs"];
    pid.and_then(name).is_some_and(|n| NAMES.contains(&n.as_str()))
}

fn is_root(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(2).map(|u| u == "0")))
        .unwrap_or(false)
}

/// The host in an `ssh` command line: the first word that is neither an
/// option nor an option's value.
pub fn ssh_host(args: &[String]) -> Option<String> {
    const TAKES_VALUE: &str = "BbcDEeFIiJLlmOopQRSWw";
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let Some(option) = a.strip_prefix('-') else {
            return Some(a.rsplit('@').next().unwrap_or(a).trim_start_matches("ssh://").to_string());
        };
        if option.len() == 1 && TAKES_VALUE.contains(option) {
            it.next();
        }
    }
    None
}

fn sounds_like_production(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| matches!(part, "prod" | "production" | "live") || part.starts_with("prod"))
}

/// Where commands typed into this pane will run, and with what power.
pub fn context(foreground: Option<i32>) -> PrivilegeContext {
    let mut c = PrivilegeContext {
        is_container: Path::new("/run/.containerenv").exists() || Path::new("/.dockerenv").exists(),
        ..Default::default()
    };
    let Some(pid) = foreground else { return c };
    if is_root(pid) {
        c.privilege = Privilege::Root;
    }
    match name(pid).as_deref() {
        Some("ssh" | "mosh-client") => {
            let host = ssh_host(&arguments(pid));
            c.is_remote = true;
            c.looks_like_production = host.as_deref().is_some_and(sounds_like_production);
            c.host_label = host;
        }
        Some("docker" | "podman" | "distrobox" | "toolbox" | "machinectl") => c.is_container = true,
        _ => {}
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    #[test]
    fn finds_the_host_of_an_ssh_command() {
        assert_eq!(ssh_host(&args("ssh me@prod-db.example.com")).as_deref(), Some("prod-db.example.com"));
        assert_eq!(ssh_host(&args("ssh -p 22 -v -i key host uptime")).as_deref(), Some("host"));
        assert_eq!(ssh_host(&args("ssh -V")), None);
    }

    #[test]
    fn production_is_told_from_words_that_contain_it() {
        assert!(sounds_like_production("db-1.prod.example.com"));
        assert!(sounds_like_production("prod2"));
        assert!(!sounds_like_production("reproduce-host"));
        assert!(!sounds_like_production("delivery.example.com"));
    }

    #[test]
    fn our_own_process_is_readable() {
        let me = std::process::id() as i32;
        assert!(name(me).is_some());
        assert!(folder(me).is_some());
        assert!(!context(Some(me)).is_remote);
    }
}
