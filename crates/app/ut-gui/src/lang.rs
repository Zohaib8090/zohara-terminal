//! The interface's words in English, Urdu and Arabic.
//!
//! The English text is the key, so the code reads normally and a missing
//! translation shows English instead of nothing. A test goes through the
//! source and fails when a text has no translation.
//!
//! egui draws letters left to right and doesn't join them. [`shown`] puts
//! right-to-left text in the order and shapes it's drawn in (`ut-bidi`).
//! [`raw`] gives the plain text, for measuring, wrapping and notifications.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The languages there are, each by its own name.
pub const LANGUAGES: [(&str, &str); 3] = [("en", "English"), ("ur", "اردو"), ("ar", "العربية")];

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}

pub fn set(id: &str) {
    CURRENT.set(LANGUAGES.iter().position(|(l, _)| *l == id).unwrap_or(0));
}

pub fn is_rtl() -> bool {
    CURRENT.get() != 0
}

fn table() -> &'static HashMap<&'static str, [&'static str; 2]> {
    static TABLE: OnceLock<HashMap<&'static str, [&'static str; 2]>> = OnceLock::new();
    TABLE.get_or_init(|| words().map(|(en, ur, ar)| (en, [ur, ar])).collect())
}

fn words() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    let lines = include_str!("words.txt").lines().filter(|l| !l.starts_with('#'));
    lines.filter_map(|l| {
        let mut parts = l.split('|');
        Some((parts.next()?, parts.next()?, parts.next()?))
    })
}

/// The text in the chosen language, as plain text. Text that isn't ours (a
/// tab's title, a theme's name) comes back as it is.
pub fn raw_any(en: &str) -> &str {
    match CURRENT.get() {
        0 => en,
        n => table().get(en).map_or(en, |w| w[n - 1]),
    }
}

pub fn raw(en: &str) -> &str {
    raw_any(en)
}

/// Plain text made ready for drawing.
pub fn shown(text: &str) -> String {
    if ut_bidi::has_rtl(text) {
        ut_bidi::display(text, is_rtl())
    } else {
        text.to_string()
    }
}

/// The text in the chosen language, ready for drawing.
pub fn t(en: &str) -> String {
    shown(raw(en))
}

/// Like [`t`], with `{}` filled in, in order.
pub fn f(en: &str, values: &[&str]) -> String {
    shown(&filled(en, values))
}

/// The same, not yet in drawing order: for `widgets::paragraph`.
pub fn filled(en: &str, values: &[&str]) -> String {
    let mut out = String::new();
    let mut values = values.iter();
    for (i, part) in raw(en).split("{}").enumerate() {
        if i > 0 {
            out.push_str(values.next().unwrap_or(&""));
        }
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text given to a function that translates.
    fn used(folder: &std::path::Path, pages: &std::path::Path, out: &mut Vec<String>) {
        // The functions whose first text argument is translated.
        let calls = ["t(", "f(", "raw(", "filled(", "section(ui, ", "note(ui, ", "action(ui, ", "button(ui, ", "main_button(ui, ", "switch(ui, ", "field(ui, ", "slider(ui, ", "optional(ui, ", "pair(ui, "];
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                used(&path, pages, out);
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text.split("#[cfg(test)]").next().unwrap();
            // Choices and lists: pairs whose words start with a capital.
            for (at, _) in code.match_indices(", \"") {
                let words = literal(&code[at + 3..]);
                let mut letters = words.chars();
                let ours = letters.next().is_some_and(|c| c.is_ascii_uppercase()) && letters.next().is_some_and(|c| c.is_ascii_lowercase() || c == ' ');
                let key = ["Ctrl", "Shift", "Alt", "Home", "End", "Esc", "Enter", "Tab"].iter().any(|k| words == *k || words.starts_with(&format!("{k}+")) || words.starts_with(&format!("{k} ")));
                if ours && !key && words != "Aa" && !words.contains('=') && (path.starts_with(pages) || path.ends_with("bars.rs") || path.ends_with("panes.rs")) {
                    out.push(words);
                }
            }
            for call in calls {
                for (at, _) in code.match_indices(&format!("{call}\"")) {
                    // The function itself, not the end of another's name.
                    let before = code[..at].chars().last().unwrap_or(' ');
                    if before.is_alphanumeric() || before == '_' {
                        continue;
                    }
                    out.push(literal(&code[at + call.len() + 1..]));
                }
            }
        }
    }

    fn literal(rest: &str) -> String {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => out.extend(chars.next()),
                c => out.push(c),
            }
        }
        out
    }

    #[test]
    fn every_text_is_translated() {
        let mut texts = Vec::new();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        used(&src, &src.join("pages"), &mut texts);
        for (name, _) in ut_system::computer() {
            texts.push(name.to_string());
        }
        texts.extend(crate::pages::Page::ALL.iter().map(|p| p.name().to_string()));
        for (group, _, name) in ut_input::shortcuts::ACTIONS {
            texts.extend([group.to_string(), name.to_string()]);
        }
        texts.extend(crate::window::action_names());
        texts.sort();
        texts.dedup();
        let missing: Vec<_> = texts.iter().filter(|t| !t.is_empty() && !table().contains_key(t.as_str())).collect();
        assert!(missing.is_empty(), "{} without a translation:\n{}", missing.len(), missing.iter().map(|m| format!("{m:?}")).collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn translations_keep_the_gaps() {
        for (en, ur, ar) in words() {
            let gaps = |s: &str| s.matches("{}").count();
            assert_eq!((gaps(en), gaps(en)), (gaps(ur), gaps(ar)), "{en}");
        }
        assert_eq!(table().len(), words().count(), "a text is in the list twice");
    }

    #[test]
    fn the_language_can_change() {
        set("ur");
        assert!(is_rtl());
        assert_eq!(raw("Settings"), "ترتیبات");
        assert_eq!(raw("some program's title"), "some program's title");
        assert!(f("{} min ago", &["5"]).contains('5'));
        set("en");
        assert_eq!(t("Settings"), "Settings");
    }
}
