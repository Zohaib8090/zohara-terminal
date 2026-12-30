//! The support report: one text file about the computer and this app, to
//! attach when asking for help. Secrets, the user's name and the
//! computer's name are taken out, and the file only goes where the user
//! puts it.

use std::fmt::Write;

/// Build the report. `app` holds lines about the app itself.
pub fn build(app: &[(String, String)]) -> String {
    let mut out = String::from("Zohara Terminal support report\n");
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            let _ = write!(out, "\n{title}\n{}\n", "-".repeat(title.len()));
            for l in lines {
                let _ = writeln!(out, "{l}");
            }
        }
    };
    section("App", app.iter().map(|(k, v)| format!("{k}: {v}")).collect());
    section("Computer", crate::computer().into_iter().map(|(k, v)| format!("{k}: {v}")).collect());
    section("Disks", crate::disks().iter().map(|d| format!("{} ({}): {}% of {}", d.folder, d.kind, d.percent(), crate::size(d.total))).collect());
    section("Services that failed", crate::services().unwrap_or_default().iter().filter(|s| s.failed).map(|s| format!("{}: {}", s.name, s.description)).collect());
    section("Latest errors", crate::errors(60).unwrap_or_default());
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    anonymous(&out, &std::env::var("USER").unwrap_or_default(), host.trim())
}

fn anonymous(text: &str, user: &str, host: &str) -> String {
    let mut out = ut_secrets::redact(text);
    for (word, with) in [(user, "user"), (host, "computer")] {
        // Very short or everyday names would tear holes in ordinary words.
        if word.len() >= 3 && !["root", "user", "localhost"].contains(&word) {
            out = out.replace(word, with);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_secrets_stay_out() {
        let t = anonymous("home /home/zara on zbox\nexport TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789", "zara", "zbox");
        assert!(!t.contains("zara") && !t.contains("zbox") && !t.contains("ghp_abc"), "{t}");
    }

    #[test]
    fn a_report_can_be_built_here() {
        let r = build(&[("Version".into(), "1".into())]);
        assert!(r.contains("Version: 1") && r.contains("Computer"));
    }
}
