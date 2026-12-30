//! Saving output as a file: plain text, Markdown, or a web page that keeps
//! the colours.

use crate::paint::ink;
use std::path::{Path, PathBuf};
use ut_grid::Terminal;
use ut_theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Markdown,
    Html,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Text => "txt",
            Format::Markdown => "md",
            Format::Html => "html",
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Lines `from..to` of a terminal as `format`. `command` is what printed
/// them, when it's one command's output.
pub fn lines(terminal: &Terminal, from: u64, to: u64, command: Option<&str>, format: Format, theme: &Theme) -> String {
    let text = terminal.text_between(from, to);
    match format {
        Format::Text => match command {
            Some(c) => format!("$ {c}\n{text}\n"),
            None => format!("{text}\n"),
        },
        Format::Markdown => {
            // A fence longer than any run of backticks inside.
            let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
            let fence = "`".repeat(longest.max(2) + 1);
            let first = command.map(|c| format!("$ {c}\n")).unwrap_or_default();
            format!("{fence}console\n{first}{text}\n{fence}\n")
        }
        Format::Html => html(terminal, from, to, command, theme),
    }
}

fn html(terminal: &Terminal, from: u64, to: u64, command: Option<&str>, theme: &Theme) -> String {
    let hex = |c: egui::Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    let title = escape(command.unwrap_or("Terminal output"));
    let mut body = String::new();
    if let Some(c) = command {
        body.push_str(&format!("<b>$ {}</b>\n", escape(c)));
    }
    for n in from..to {
        let Some((cells, wrapped)) = terminal.grid().line(n) else { continue };
        let end = if wrapped { cells.len() } else { cells.iter().rposition(|c| !c.text.trim().is_empty() || c.style.bg != ut_grid::Color::Default).map_or(0, |i| i + 1) };
        let mut open: Option<ut_grid::Style> = None;
        for cell in cells[..end].iter().filter(|c| c.width != 0) {
            if open != Some(cell.style) {
                if open.is_some() {
                    body.push_str("</span>");
                }
                let i = ink(&cell.style, theme);
                let mut css = format!("color:{}", hex(i.color));
                if let Some(b) = i.background {
                    css.push_str(&format!(";background:{}", hex(b)));
                }
                for (on, rule) in [(cell.style.bold, ";font-weight:bold"), (i.italic, ";font-style:italic"), (i.underline, ";text-decoration:underline"), (i.strike, ";text-decoration:line-through")] {
                    if on {
                        css.push_str(rule);
                    }
                }
                body.push_str(&format!("<span style=\"{css}\">"));
                open = Some(cell.style);
            }
            body.push_str(&escape(&cell.text));
        }
        if open.is_some() {
            body.push_str("</span>");
        }
        if !wrapped {
            body.push('\n');
        }
    }
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n<title>{title}</title>\n<body style=\"margin:0;background:{};color:{}\">\n<pre dir=\"ltr\" style=\"margin:24px;font:14px/1.4 monospace\">{body}</pre>\n</body>\n</html>\n",
        theme.background.hex(),
        theme.foreground.hex()
    )
}

/// A file name that isn't taken yet, in the user's documents folder.
pub fn free_path(folder: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("{stem}.{extension}"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| folder.join(format!("{stem}-{n}.{extension}"))).find(|p| !p.exists()).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> Terminal {
        let mut t = Terminal::new(12, 3);
        t.feed(b"\x1b[31mred\x1b[0m <b>\r\n```x");
        t
    }

    #[test]
    fn html_keeps_colours_and_escapes_text() {
        let theme = ut_theme::zohara_dark();
        let h = lines(&terminal(), 0, 2, Some("echo \"<x>\""), Format::Html, &theme);
        assert!(h.contains(&format!("color:{}", theme.ansi[1].hex())), "{h}");
        assert!(h.contains("&lt;b&gt;") && h.contains("$ echo &quot;&lt;x&gt;&quot;") && !h.contains("<b>\n"));
    }

    #[test]
    fn a_fence_in_the_output_doesnt_end_the_markdown_block() {
        let m = lines(&terminal(), 0, 2, None, Format::Markdown, &ut_theme::zohara_dark());
        assert!(m.starts_with("````console\n") && m.ends_with("\n````\n"), "{m}");
    }

    #[test]
    fn existing_files_are_never_replaced() {
        let d = std::env::temp_dir().join(format!("ut-export-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "x").unwrap();
        assert_eq!(free_path(&d, "a", "txt"), d.join("a-2.txt"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
