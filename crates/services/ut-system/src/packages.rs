//! Finding packages, and the commands that install, remove and update them.

use crate::{has, read};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub repository: String,
    pub description: String,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Install(String),
    Remove(String),
    UpdateAll,
}

/// Is this computer's package manager pacman?
pub fn available() -> bool {
    has("pacman")
}

/// Letters pacman allows in a name. It ends up in a command line, so
/// anything else is refused rather than quoted.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(['-', '.']) && name.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))
}

/// The command for a change. Pacman itself lists what it will do and asks
/// before doing it.
pub fn command(change: &Change) -> Option<String> {
    match change {
        Change::Install(n) => valid_name(n).then(|| format!("sudo pacman -S {n}")),
        Change::Remove(n) => valid_name(n).then(|| format!("sudo pacman -Rs {n}")),
        // Never -Sy with a package: half an update breaks Arch systems.
        Change::UpdateAll => Some("sudo pacman -Syu".into()),
    }
}

pub fn search(words: &str) -> Vec<Package> {
    let words: Vec<&str> = words.split_whitespace().filter(|w| !w.starts_with('-')).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["-Ss", "--"];
    args.extend(&words);
    let mut found = read("pacman", &args).map(|t| parse_search(&t)).unwrap_or_default();
    let exact = words.join("-").to_lowercase();
    found.sort_by_key(|p| (p.name != exact, !p.name.starts_with(&exact), !p.installed));
    found
}

fn parse_search(text: &str) -> Vec<Package> {
    let mut out: Vec<Package> = Vec::new();
    for line in text.lines() {
        if let Some(description) = line.strip_prefix("    ") {
            if let Some(p) = out.last_mut() {
                p.description = description.trim().to_string();
            }
            continue;
        }
        let mut w = line.split_whitespace();
        if let (Some((repository, name)), Some(version)) = (w.next().and_then(|n| n.split_once('/')), w.next()) {
            out.push(Package { name: name.into(), version: version.into(), repository: repository.into(), description: String::new(), installed: line.contains("[installed") });
        }
    }
    out
}

/// Packages the user asked for (not those that came along with others).
pub fn chosen() -> Vec<(String, String)> {
    let text = read("pacman", &["-Qe"]).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once(' ')).map(|(n, v)| (n.to_string(), v.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_results_are_read() {
        let t = "extra/htop 3.4.1-1 [installed]\n    Interactive process viewer\ncore/bash 5.3-1 (base) [installed: 5.2-1]\n    The GNU shell\nextra/btop 1.4-1\n    A monitor\n";
        let p = parse_search(t);
        assert_eq!(p.len(), 3);
        assert_eq!((p[0].name.as_str(), p[0].installed, p[0].description.as_str()), ("htop", true, "Interactive process viewer"));
        assert!(p[1].installed && !p[2].installed);
    }

    #[test]
    fn only_real_package_names_reach_a_command() {
        assert_eq!(command(&Change::Install("gtk4".into())).as_deref(), Some("sudo pacman -S gtk4"));
        for bad in ["a b", "--noconfirm", "x;rm -rf ~", "$(id)", ""] {
            assert_eq!(command(&Change::Install(bad.into())), None, "{bad}");
            assert_eq!(command(&Change::Remove(bad.into())), None, "{bad}");
        }
    }
}
