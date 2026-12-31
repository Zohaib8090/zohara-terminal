//! Reading the command line off the screen for the Enter check.
//!
//! The app keeps its own copy of what was typed, but history recall, Tab
//! completion and other line editing happen inside the shell, where that
//! copy can't follow. The text is on screen, though. When the copy is out
//! of date, these functions work out what Enter would run from the screen.
//!
//! Finding where a prompt ends is guesswork without the shell's marks, so
//! [`suspicious_part`] doesn't guess: it checks the line from every word
//! on. A dangerous command is found whatever the prompt looks like; the
//! price is an occasional question about a line that only mentions one.

use ut_safety::{analyze, PrivilegeContext, Report, Risk};

/// The part of a whole screen line (prompt and all) that `ut-safety` finds
/// risky at `threshold` or above, with its report. `None` finds nothing.
pub fn suspicious_part(line: &str, privilege: &PrivilegeContext, threshold: Option<Risk>) -> Option<(String, Report)> {
    let threshold = threshold?;
    let mut starts = vec![0];
    let mut previous_space = false;
    for (i, c) in line.char_indices() {
        if previous_space && !c.is_whitespace() {
            starts.push(i);
        }
        previous_space = c.is_whitespace();
    }
    // Commands long past the first screenful of words are checked from
    // their start anyway; this only bounds the work.
    starts
        .into_iter()
        .take(60)
        .filter_map(|at| {
            let part = &line[at..];
            let report = analyze(part, privilege);
            report.highest_risk().filter(|r| *r >= threshold).map(|risk| (risk, part, report))
        })
        // The highest risk; among equals the earliest, which is the longest text.
        .reduce(|best, next| if next.0 > best.0 { next } else { best })
        .map(|(_, part, report)| (part.to_string(), report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(line: &str) -> Option<String> {
        suspicious_part(line, &PrivilegeContext::local_normal_user(), Some(Risk::Medium)).map(|(p, _)| p)
    }

    #[test]
    fn finds_the_command_behind_any_prompt() {
        for prompt in ["$ ", "user@host:~/a b$ ", "~/src main* ❯ ", "[12:30] λ "] {
            assert_eq!(check(&format!("{prompt}rm -rf /")).as_deref(), Some("rm -rf /"), "{prompt}");
        }
    }

    #[test]
    fn harmless_lines_pass() {
        for line in ["user@host:~$ ls -la", "$ git status", "", "❯ cargo test --workspace"] {
            assert_eq!(check(line), None, "{line}");
        }
    }
}
