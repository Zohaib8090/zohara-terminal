//! `ut-secrets`: finding passwords, keys and tokens in text so they can be
//! kept out of the history file, exports, support bundles and questions to
//! an AI model (Section 18 "Secret redaction", "Token detection").
//!
//! It works on shapes, not meaning: well-known token prefixes, `password=`
//! and its relatives, credentials inside URLs, private key blocks, and
//! flags that take a secret. It will miss a password that looks like an
//! ordinary word, so it lowers the risk of a leak; it doesn't rule it out.

pub mod vault;

/// What a hidden secret is replaced with.
pub const HIDDEN: &str = "[hidden]";

/// Prefixes that give a token away, with the least length of the rest.
const PREFIXES: [(&str, usize); 24] = [
    ("ghp_", 20), ("gho_", 20), ("ghu_", 20), ("ghs_", 20), ("ghr_", 20), ("github_pat_", 20), ("glpat-", 16),
    ("sk-", 20), ("sk_live_", 10), ("sk_test_", 10), ("rk_live_", 10), ("xoxb-", 10), ("xoxp-", 10), ("xoxa-", 10),
    ("xapp-", 10), ("AKIA", 16), ("ASIA", 16), ("AIza", 30), ("ya29.", 20), ("npm_", 30), ("pypi-", 30),
    ("hf_", 20), ("dop_v1_", 30), ("SG.", 30),
];

/// Names whose value is a secret, compared in lower case.
const NAMES: [&str; 14] = [
    "password", "passwd", "passphrase", "secret", "token", "api_key", "apikey", "api-key", "access_key", "access-key",
    "private_key", "client_secret", "auth_key", "credential",
];

fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    NAMES.iter().any(|k| n.contains(k)) || n == "pass" || n.ends_with("_pass") || n == "pw" || n == "pwd_hash"
}

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-.+/=".contains(c)
}

/// Does `word` look like a token by itself?
fn is_token(word: &str) -> bool {
    if PREFIXES.iter().any(|(p, n)| word.strip_prefix(p).is_some_and(|rest| rest.len() >= *n && rest.chars().all(token_char))) {
        return true;
    }
    // A JSON Web Token: three base64 parts, the first starting `{"`.
    word.starts_with("eyJ") && word.matches('.').count() == 2 && word.len() > 40 && word.chars().all(token_char)
}

/// `text` with everything that looks like a secret replaced.
pub fn redact(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_key = false;
    for line in text.split('\n') {
        if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY") {
            in_key = true;
            out.push(HIDDEN.into());
            continue;
        }
        if in_key {
            in_key = !line.contains("-----END ");
            continue;
        }
        out.push(redact_line(line));
    }
    out.join("\n")
}

fn redact_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut hide_next = false;
    let program = line.split_whitespace().find(|w| *w != "sudo").unwrap_or("").rsplit('/').next().unwrap_or("");
    for piece in split_keeping_spaces(line) {
        if piece.trim().is_empty() {
            out.push_str(piece);
            continue;
        }
        if std::mem::take(&mut hide_next) && !(piece.starts_with('-') && piece.len() > 1) {
            // `Authorization: Bearer xyz`: the scheme isn't the secret.
            if matches!(piece.trim_matches(['"', '\'']).to_ascii_lowercase().as_str(), "bearer" | "basic" | "token" | "=" | ":") {
                out.push_str(piece);
                hide_next = true;
            } else {
                let quote = piece.chars().last().filter(|c| matches!(c, '"' | '\''));
                out.push_str(HIDDEN);
                out.extend(quote.filter(|q| !piece.starts_with(*q)));
            }
            continue;
        }
        out.push_str(&redact_word(piece, program, &mut hide_next));
    }
    out
}

fn redact_word(word: &str, program: &str, hide_next: &mut bool) -> String {
    let bare = word.trim_matches(['"', '\'', ',', ';', '(', ')']);
    if is_token(bare) {
        return word.replace(bare, HIDDEN);
    }
    // user:password@host inside a URL.
    if let Some(scheme) = word.find("://") {
        let rest = &word[scheme + 3..];
        let host_end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..host_end].rfind('@') {
            if let Some(colon) = rest[..at].find(':') {
                return format!("{}{}:{HIDDEN}{}", &word[..scheme + 3], &rest[..colon], &rest[at..]);
            }
        }
    }
    // name=value, --name=value, "name": value, name: value.
    if let Some(at) = word.find(['=', ':']) {
        let (name, value) = (&word[..at], &word[at + 1..]);
        let is_header = name.eq_ignore_ascii_case("authorization") || name.trim_start_matches(['"', '\'']).eq_ignore_ascii_case("authorization");
        if secret_name(name.trim_matches(['"', '\'', '-', '{', '('])) || is_header {
            if value.trim_matches(['"', '\'']).is_empty() {
                *hide_next = true;
                return word.to_string();
            }
            // A variable isn't the secret itself.
            if value.trim_start_matches('"').starts_with('$') {
                return word.to_string();
            }
            return format!("{name}{}{HIDDEN}", &word[at..at + 1]);
        }
        let parts: Vec<&str> = value.split(',').collect();
        if parts.iter().any(|p| is_token(p.trim_matches(['"', '\'']))) {
            return format!("{name}{}{HIDDEN}", &word[at..at + 1]);
        }
    }
    if let Some(flag) = word.strip_prefix("--") {
        *hide_next = secret_name(flag) && !flag.contains("file") && !flag.contains("stdin");
        return word.to_string();
    }
    // -pSECRET is how these take a password; elsewhere -p is something else.
    if matches!(program, "mysql" | "mysqldump" | "mariadb" | "sshpass") && word.starts_with("-p") {
        if word.len() > 2 {
            return format!("-p{HIDDEN}");
        }
        *hide_next = program == "sshpass";
    }
    if program == "curl" && matches!(word, "-u" | "--user") {
        *hide_next = true;
    }
    word.to_string()
}

fn split_keeping_spaces(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut space = None;
    for (i, c) in line.char_indices() {
        let now = c.is_whitespace();
        if space.is_some_and(|s| s != now) {
            out.push(&line[start..i]);
            start = i;
        }
        space = Some(now);
    }
    if start < line.len() {
        out.push(&line[start..]);
    }
    out
}

/// Does `text` hold something that looks like a secret?
pub fn has_secret(text: &str) -> bool {
    redact(text) != text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_what_looks_secret() {
        for (input, want) in [
            ("export API_KEY=abc123", "export API_KEY=[hidden]"),
            ("mysql -u root -phunter2 db", "mysql -u root -p[hidden] db"),
            ("tool --password hunter2 --verbose", "tool --password [hidden] --verbose"),
            ("tool --token=xyz", "tool --token=[hidden]"),
            ("git clone https://me:pw@host/x.git", "git clone https://me:[hidden]@host/x.git"),
            ("curl -H \"Authorization: Bearer abcdef\" x", "curl -H \"Authorization: Bearer [hidden]\" x"),
            ("curl -u me:pw https://x", "curl -u [hidden] https://x"),
        ] {
            assert_eq!(redact(input), want);
        }
    }

    #[test]
    fn hides_known_tokens_anywhere() {
        let gh = format!("ghp_{}", "a1B2".repeat(9));
        assert_eq!(redact(&format!("echo {gh}")), "echo [hidden]");
        assert_eq!(redact(&format!("x \"{gh}\"")), "x \"[hidden]\"");
        assert!(has_secret(&format!("eyJ{}.{}.{}", "a".repeat(20), "b".repeat(20), "c".repeat(20))));
    }

    #[test]
    fn hides_a_private_key_whole() {
        let begin = ["-----BEGIN ", "OPENSSH PRIVATE KEY-----"].concat();
        let end = ["-----END ", "OPENSSH PRIVATE KEY-----"].concat();
        assert_eq!(redact(&format!("a\n{begin}\nxxxx\nyyyy\n{end}\nb")), "a\n[hidden]\nb");
    }

    #[test]
    fn leaves_ordinary_commands_alone() {
        for line in [
            "ls -la /etc", "git commit -m 'fix token parser'", "mkdir -p a/b", "ssh -p 22 host", "passwd zohaib",
            "docker run -p 80:80 nginx", "echo $API_TOKEN", "export TOKEN=$OTHER", "gpg --passphrase-file f x",
            "  two  spaces  ", "",
        ] {
            assert_eq!(redact(line), line);
        }
    }
}
