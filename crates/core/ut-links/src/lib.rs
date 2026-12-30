//! `ut-links`: things in terminal output worth a click (Section 8 "Files,
//! paths, and links").
//!
//! [`find`] reads one line of text and returns what it recognises, with
//! character positions so a front end can underline it. It only looks at
//! the text; whether a path really exists is the caller's question
//! ([`resolve`] answers it against a folder), which keeps a line full of
//! slashes from turning into a row of dead links.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Url(String),
    /// A file or folder, with the line and column if the text gave them
    /// (`src/main.rs:10:5`, the way compilers point at an error).
    Path { path: String, line: Option<u32>, column: Option<u32> },
    Email(String),
    Ip(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// First and one past the last character (not byte) in the line.
    pub start: usize,
    pub end: usize,
    pub target: Target,
}

const SCHEMES: [&str; 6] = ["https://", "http://", "file://", "ftp://", "ssh://", "git://"];

/// What an address a program hid behind other words (OSC 8) points to.
/// Only kinds that open in a browser, mail program or file manager; a
/// file has to be on this computer.
pub fn hidden(address: &str) -> Option<Target> {
    let lower = address.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(Target::Url(address.to_string()))
    } else if lower.starts_with("mailto:") {
        Some(Target::Email(address["mailto:".len()..].split('?').next()?.to_string()))
    } else if let Some(rest) = lower.strip_prefix("file://") {
        let host = rest.split('/').next()?;
        let here = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_ascii_lowercase();
        let local = host.is_empty() || host == "localhost" || host == here;
        Some(Target::Path { path: folder_from_osc7(address).filter(|_| local)?, line: None, column: None })
    } else {
        None
    }
}

fn is_break(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | ';' | '│' | '║')
}

/// Everything clickable in `line`, left to right.
pub fn find(line: &str) -> Vec<Link> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if is_break(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !is_break(chars[i]) {
            i += 1;
        }
        if let Some(link) = word(&chars, start, i) {
            out.push(link);
        }
    }
    out
}

/// Look at one word, `chars[start..end]`.
fn word(chars: &[char], mut start: usize, mut end: usize) -> Option<Link> {
    // `see(https://x.y)` and `error=/tmp/a` start inside the word.
    let text = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let whole = text(start, end);
    for scheme in SCHEMES {
        if let Some(at) = whole.find(scheme) {
            let s = start + whole[..at].chars().count();
            let e = trim_end(chars, s, end);
            let url = text(s, e);
            return (url.len() > scheme.len()).then_some(Link { start: s, end: e, target: Target::Url(url) });
        }
    }
    while start < end && matches!(chars[start], '(' | '[' | '{' | ',') {
        start += 1;
    }
    end = trim_end(chars, start, end);
    // `--> src/main.rs:3:1` has the arrow as its own word; `key=/path` doesn't.
    if let Some(eq) = chars[start..end].iter().position(|&c| c == '=') {
        if chars.get(start + eq + 1).is_some_and(|c| matches!(c, '/' | '~' | '.')) {
            start += eq + 1;
        }
    }
    if start >= end {
        return None;
    }
    let w = text(start, end);
    let link = |target| Some(Link { start, end, target });

    if let Some((user, host)) = w.split_once('@') {
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c));
        if ok(user) && ok(host) && host.contains('.') && !host.ends_with('.') {
            return link(Target::Email(w));
        }
        return None;
    }
    if is_ip(&w) {
        return link(Target::Ip(w));
    }
    if w.starts_with("www.") && w.matches('.').count() >= 2 {
        return link(Target::Url(format!("https://{w}")));
    }

    // file:line:column, file:line, or file(line,column).
    let (path, line, column) = split_position(&w);
    let name = path.rsplit('/').next().unwrap_or("");
    let has_extension = name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && (1..=6).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic())
    });
    let looks_like_path = path.starts_with('/') || path.starts_with("~/") || path.starts_with("./") || path.starts_with("../") || (path.contains('/') && !path.contains("//"));
    let plausible = path.len() > 1 && path != "//" && !path.chars().all(|c| matches!(c, '/' | '.' | '-'));
    if plausible && ((looks_like_path && !path.starts_with('-')) || (has_extension && line.is_some())) {
        return link(Target::Path { path: path.to_string(), line, column });
    }
    // A bare file name (`Cargo.toml`): the caller checks that it exists.
    if plausible && has_extension && !name.starts_with('-') {
        return link(Target::Path { path: path.to_string(), line: None, column: None });
    }
    None
}

/// Drop punctuation that ends a sentence, and a closing bracket whose
/// opening one isn't part of the word.
fn trim_end(chars: &[char], start: usize, mut end: usize) -> usize {
    while end > start {
        let last = chars[end - 1];
        let unbalanced = |open: char, close: char| {
            let count = |c: char| chars[start..end].iter().filter(|&&x| x == c).count();
            last == close && count(close) > count(open)
        };
        if matches!(last, '.' | ',' | ':' | '!' | '?' | '…') || unbalanced('(', ')') || unbalanced('[', ']') || unbalanced('{', '}') {
            end -= 1;
        } else {
            break;
        }
    }
    end
}

fn split_position(w: &str) -> (&str, Option<u32>, Option<u32>) {
    if let Some(open) = w.strip_suffix(')').and_then(|w| w.rfind('(')) {
        let mut nums = w[open + 1..w.len() - 1].split(',').map(|n| n.trim().parse::<u32>());
        if let Some(Ok(line)) = nums.next() {
            return (&w[..open], Some(line), nums.next().and_then(Result::ok));
        }
    }
    let mut parts = w.rsplitn(3, ':');
    let last = parts.next().unwrap_or("");
    let middle = parts.next();
    let first = parts.next();
    match (first, middle, last.parse::<u32>()) {
        (Some(path), Some(mid), Ok(col)) if !path.is_empty() => match mid.parse::<u32>() {
            Ok(line) => (path, Some(line), Some(col)),
            Err(_) => (&w[..w.len() - last.len() - 1], Some(col), None),
        },
        (None, Some(path), Ok(line)) if !path.is_empty() => (path, Some(line), None),
        _ => (w, None, None),
    }
}

fn is_ip(w: &str) -> bool {
    let (host, port) = w.split_once(':').map(|(h, p)| (h, Some(p))).unwrap_or((w, None));
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.len() <= 3 && p.parse::<u8>().is_ok()) && port.is_none_or(|p| p.parse::<u16>().is_ok())
}

/// The real file a path in the output means, seen from `cwd`. `None` when
/// there is no such file, so it shouldn't be shown as a link.
pub fn resolve(path: &str, cwd: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let full = if let Some(rest) = path.strip_prefix("~/") {
        home?.join(rest)
    } else if path.starts_with('/') {
        PathBuf::from(path)
    } else {
        cwd?.join(path)
    };
    if full.exists() {
        return Some(full);
    }
    // git diff names files a/src/x and b/src/x.
    let bare = path.strip_prefix("a/").or_else(|| path.strip_prefix("b/"))?;
    Some(cwd?.join(bare)).filter(|p| p.exists())
}

/// Quote a path for typing into a shell. Only quoted when it has to be.
pub fn shell_quote(path: &str) -> String {
    let plain = !path.is_empty() && path.chars().all(|c| c.is_alphanumeric() || "/._-+,@%:=".contains(c)) && !path.starts_with('-');
    if plain {
        path.to_string()
    } else if path.starts_with('-') {
        format!("'./{}'", path.replace('\'', r"'\''"))
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// The folder in an OSC 7 report (`file://host/some/path`, percent-encoded).
pub fn folder_from_osc7(report: &str) -> Option<String> {
    let rest = report.strip_prefix("file://").unwrap_or(report);
    let path = &rest[rest.find('/')?..];
    let raw = path.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = (raw[i] == b'%').then(|| raw.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(raw[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Target {
        let found = find(line);
        assert_eq!(found.len(), 1, "{line}: {found:?}");
        found[0].target.clone()
    }

    #[test]
    fn urls_lose_the_sentence_around_them() {
        assert_eq!(one("see https://a.b/c?d=1."), Target::Url("https://a.b/c?d=1".into()));
        assert_eq!(one("(https://a.b/w_(x))"), Target::Url("https://a.b/w_(x)".into()));
        let l = &find("go to http://x.y, now")[0];
        assert_eq!((l.start, l.end), (6, 16));
    }

    #[test]
    fn compiler_positions() {
        let p = |path: &str, line, column| Target::Path { path: path.into(), line, column };
        assert_eq!(one("  --> src/main.rs:10:5"), p("src/main.rs", Some(10), Some(5)));
        assert_eq!(one("main.c:3: error"), p("main.c", Some(3), None));
        assert_eq!(one("Program.cs(12,8):"), p("Program.cs", Some(12), Some(8)));
        assert_eq!(one("config=/etc/x.conf"), p("/etc/x.conf", None, None));
    }

    #[test]
    fn mail_and_addresses() {
        assert_eq!(one("from me@example.com"), Target::Email("me@example.com".into()));
        assert_eq!(one("listening on 127.0.0.1:8080"), Target::Ip("127.0.0.1:8080".into()));
    }

    #[test]
    fn ordinary_words_are_not_links() {
        for line in ["total 48", "drwxr-xr-x 2 root", "1.2.3", "a - b", "// comment", "--flag", "12:30:55", "and/or".split('/').next().unwrap()] {
            assert!(find(line).is_empty(), "{line}: {:?}", find(line));
        }
    }

    #[test]
    fn positions_count_characters_not_bytes() {
        let l = &find("é é /etc/hosts")[0];
        assert_eq!((l.start, l.end), (4, 14));
    }

    #[test]
    fn paths_resolve_only_when_real() {
        let dir = std::env::temp_dir().join(format!("ut-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "").unwrap();
        assert_eq!(resolve("src/a.rs", Some(&dir), None), Some(dir.join("src/a.rs")));
        assert_eq!(resolve("b/src/a.rs", Some(&dir), None), Some(dir.join("src/a.rs")));
        assert_eq!(resolve("~/src", None, Some(&dir)), Some(dir.join("src")));
        assert_eq!(resolve("src/none.rs", Some(&dir), None), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn quoting_for_the_shell() {
        assert_eq!(shell_quote("/etc/hosts"), "/etc/hosts");
        assert_eq!(shell_quote("/a b/it's"), r"'/a b/it'\''s'");
        assert_eq!(shell_quote("-rf"), "'./-rf'");
        assert_eq!(shell_quote("$(reboot)"), "'$(reboot)'");
    }

    #[test]
    fn folders_from_the_shell() {
        assert_eq!(folder_from_osc7("file://pc/home/z/My%20Files").as_deref(), Some("/home/z/My Files"));
        assert_eq!(folder_from_osc7("file:///tmp").as_deref(), Some("/tmp"));
    }

    #[test]
    fn hidden_addresses_open_only_in_safe_kinds() {
        assert_eq!(hidden("https://a.org/b"), Some(Target::Url("https://a.org/b".into())));
        assert_eq!(hidden("mailto:a@b.org?body=x"), Some(Target::Email("a@b.org".into())));
        assert_eq!(hidden("file:///tmp/a%20b"), Some(Target::Path { path: "/tmp/a b".into(), line: None, column: None }));
        for no in ["javascript:alert(1)", "ssh://x", "file://elsewhere.example/etc/passwd", "apt:thing", ""] {
            assert_eq!(hidden(no), None, "{no}");
        }
    }
}
