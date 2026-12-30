//! `zohara`: the command line's way into the terminal's own parts: the
//! safety check, for scripts and shell hooks, and sessions that keep
//! running after their window closes.

mod session;

use std::env;
use std::io::{self, Read};
use std::process::ExitCode;

use ut_safety::{analyze, analyze_paste, PrivilegeContext, Risk};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("check") => cmd_check(&args[1..]),
        Some("paste") => cmd_paste(&args[1..]),
        Some("session") => session::main(&args[1..]),
        Some("--help") | Some("-h") | None => {
            print_help();
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("zohara: unknown subcommand `{other}`\n");
            print_help();
            ExitCode::from(2)
        }
    }
}

fn print_help() {
    println!(
        "zohara: parts of Zohara Terminal for the command line\n\
         \n\
         USAGE:\n\
         \x20   zohara check <command...>   Analyze a command line for destructive/risky behavior\n\
         \x20   zohara paste                Analyze piped-in text as a pasted block (reads stdin)\n\
         \x20   zohara session              Shells that keep running after their window closes\n\
         \n\
         `check` and `paste` print JSON with --json as their first word.\n\
         \n\
         Exit status: 0 if nothing above 'low' risk was found, 1 otherwise."
    );
}

/// The command line to check. One word is taken as a whole line, the way a
/// shell hook passes it; several are put back together with the quotes the
/// shell took off, so `check rm "my file"` isn't read as three words.
fn read_command_arg(rest: &[String]) -> String {
    match rest {
        [line] => line.clone(),
        words => words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" "),
    }
}

fn quote(word: &str) -> String {
    // What a shell would treat specially inside a word it had quoted.
    // Operators given as words of their own (`'&&'`, `'|'`) are meant.
    let operator = ["&&", "||", "|", ";", ">", ">>", "<", "&"].contains(&word);
    let plain = !word.is_empty() && !word.contains(|c: char| c.is_whitespace() || "'\"\\$`&|;<>()*?[]#!".contains(c));
    if plain || operator {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

fn risk_name(risk: Risk) -> &'static str {
    match risk {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
        Risk::Critical => "critical",
    }
}

fn findings_json(findings: &[ut_safety::Finding]) -> Vec<serde_json::Value> {
    findings
        .iter()
        .map(|f| serde_json::json!({"risk": risk_name(f.risk), "category": f.category, "explanation": f.explanation, "suggestion": f.suggestion, "type_to_confirm": f.type_to_confirm}))
        .collect()
}

fn verdict(highest: Option<Risk>) -> ExitCode {
    if highest.unwrap_or(Risk::Low) >= Risk::Medium {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_check(rest: &[String]) -> ExitCode {
    let (json, rest) = match rest.first() {
        Some(f) if f == "--json" => (true, &rest[1..]),
        _ => (false, rest),
    };
    if rest.is_empty() {
        eprintln!("zohara check: expected a command, e.g. `zohara check rm -rf /`");
        return ExitCode::from(2);
    }
    let line = read_command_arg(rest);
    let ctx = PrivilegeContext::local_normal_user();
    let report = analyze(&line, &ctx);
    if json {
        println!("{}", serde_json::json!({"command": line, "risk": report.highest_risk().map(risk_name), "findings": findings_json(&report.findings)}));
        return verdict(report.highest_risk());
    }

    if report.is_empty() {
        println!("No risky patterns detected in: {line}");
        return ExitCode::SUCCESS;
    }

    println!("Checked: {line}\n");
    for f in &report.findings {
        print_finding(f.risk, f.category, &f.explanation, f.suggestion.as_deref(), f.type_to_confirm);
    }

    verdict(report.highest_risk())
}

fn cmd_paste(rest: &[String]) -> ExitCode {
    let mut input = String::new();
    if io::stdin().read_to_string(&mut input).is_err() {
        eprintln!("zohara paste: failed to read stdin");
        return ExitCode::from(2);
    }
    let ctx = PrivilegeContext::local_normal_user();
    let report = analyze_paste(&input, &ctx);
    if rest.first().is_some_and(|f| f == "--json") {
        let hidden: Vec<_> = report.paste_findings.iter().map(|f| serde_json::json!({"risk": risk_name(f.risk), "category": f.category, "explanation": f.explanation})).collect();
        println!("{}", serde_json::json!({"risk": report.highest_risk().map(risk_name), "suspicious": report.is_suspicious(), "paste": hidden, "commands": findings_json(&report.command_findings)}));
        return verdict(report.highest_risk());
    }

    if !report.is_suspicious() {
        println!("Paste looks clean ({} bytes).", input.len());
        return ExitCode::SUCCESS;
    }

    println!("Paste preview:\n{}\n", report.visible_preview);
    for f in &report.paste_findings {
        print_finding(f.risk, f.category, &f.explanation, None, false);
    }
    for f in &report.command_findings {
        print_finding(f.risk, f.category, &f.explanation, f.suggestion.as_deref(), f.type_to_confirm);
    }

    verdict(report.highest_risk())
}

fn print_finding(risk: Risk, category: &str, explanation: &str, suggestion: Option<&str>, type_to_confirm: bool) {
    let tag = match risk {
        Risk::Low => "LOW",
        Risk::Medium => "MEDIUM",
        Risk::High => "HIGH",
        Risk::Critical => "CRITICAL",
    };
    println!("[{tag}] {category}: {explanation}");
    if let Some(s) = suggestion {
        println!("  suggestion: {s}");
    }
    if type_to_confirm {
        println!("  (this would require type-to-confirm before running)");
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &[&str]) -> String {
        read_command_arg(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn quoted_words_stay_whole() {
        assert_eq!(line(&["rm", "my file"]), "rm 'my file'");
        assert_eq!(line(&["echo", "it's; rm -rf /"]), r"echo 'it'\''s; rm -rf /'");
        assert_eq!(line(&["a", "&&", "b"]), "a && b");
        assert_eq!(line(&["rm -rf /"]), "rm -rf /");
    }
}
