//! The window's shortcuts: what can have one, the two built-in styles, and
//! a person's own set. Everything that shows or acts on a key reads it from
//! here, so a changed key is changed everywhere.

use crate::{Key, Modifiers};
use std::collections::BTreeMap;
use std::fmt;

/// Everything that can have a shortcut: group, id and words. The ids are
/// the window's actions; the settings file uses them too.
pub const ACTIONS: &[(&str, &str, &str)] = &[
    ("Text", "copy", "Copy"),
    ("Text", "paste", "Paste"),
    ("Text", "select-all", "Select everything"),
    ("Text", "find", "Search"),
    ("Text", "larger", "Larger text"),
    ("Text", "smaller", "Smaller text"),
    ("Text", "normal-size", "Normal text size"),
    ("Text", "scroll-up", "Scroll up"),
    ("Text", "scroll-down", "Scroll down"),
    ("Text", "previous-command", "Go to the previous command"),
    ("Text", "next-command", "Go to the next command"),
    ("Tabs", "new-tab", "New tab"),
    ("Tabs", "close-tab", "Close tab"),
    ("Tabs", "reopen-tab", "Open the closed tab again"),
    ("Tabs", "duplicate-tab", "Duplicate tab"),
    ("Tabs", "rename-tab", "Rename tab"),
    ("Tabs", "next-tab", "Next tab"),
    ("Tabs", "previous-tab", "Previous tab"),
    ("Tabs", "tab-1", "Tab 1"),
    ("Tabs", "tab-2", "Tab 2"),
    ("Tabs", "tab-3", "Tab 3"),
    ("Tabs", "tab-4", "Tab 4"),
    ("Tabs", "tab-5", "Tab 5"),
    ("Tabs", "tab-6", "Tab 6"),
    ("Tabs", "tab-7", "Tab 7"),
    ("Tabs", "tab-8", "Tab 8"),
    ("Tabs", "tab-9", "Tab 9"),
    ("Split panes", "split-right", "Split to the right"),
    ("Split panes", "split-down", "Split below"),
    ("Split panes", "close-pane", "Close this pane"),
    ("Split panes", "zoom", "Show only this pane"),
    ("Split panes", "focus-left", "Go to the pane on the left"),
    ("Split panes", "focus-right", "Go to the pane on the right"),
    ("Split panes", "focus-up", "Go to the pane above"),
    ("Split panes", "focus-down", "Go to the pane below"),
    ("Split panes", "resize-left", "Move the border left"),
    ("Split panes", "resize-right", "Move the border right"),
    ("Split panes", "resize-up", "Move the border up"),
    ("Split panes", "resize-down", "Move the border down"),
    ("Window", "new-window", "New window"),
    ("Window", "palette", "Do anything by name"),
    ("Window", "page-history", "Command history"),
    ("Window", "page-settings", "Settings"),
    ("Window", "page-keys", "Keyboard shortcuts"),
    ("Window", "full-screen", "Full screen"),
    ("Window", "quit", "Close the window"),
    ("Window", "tmux-keys", "Start a tmux command"),
];

/// As in other terminals on Linux.
const LINUX: &[(&str, &str)] = &[
    ("copy", "Ctrl+Shift+C"),
    ("paste", "Ctrl+Shift+V"),
    ("select-all", "Ctrl+Shift+A"),
    ("find", "Ctrl+Shift+F"),
    ("larger", "Ctrl+Plus, Ctrl+=, Ctrl+Shift+Plus, Ctrl+Shift+="),
    ("smaller", "Ctrl+Minus"),
    ("normal-size", "Ctrl+0"),
    ("scroll-up", "Shift+PageUp"),
    ("scroll-down", "Shift+PageDown"),
    ("previous-command", "Ctrl+Shift+PageUp"),
    ("next-command", "Ctrl+Shift+PageDown"),
    ("new-tab", "Ctrl+Shift+T"),
    ("close-tab", "Ctrl+Shift+W"),
    ("reopen-tab", "Ctrl+Shift+U"),
    ("next-tab", "Ctrl+Tab, Ctrl+PageDown"),
    ("previous-tab", "Ctrl+Shift+Tab, Ctrl+PageUp"),
    ("tab-1", "Alt+1"),
    ("tab-2", "Alt+2"),
    ("tab-3", "Alt+3"),
    ("tab-4", "Alt+4"),
    ("tab-5", "Alt+5"),
    ("tab-6", "Alt+6"),
    ("tab-7", "Alt+7"),
    ("tab-8", "Alt+8"),
    ("tab-9", "Alt+9"),
    ("split-right", "Ctrl+Shift+D"),
    ("split-down", "Ctrl+Shift+E"),
    ("close-pane", "Ctrl+Shift+Q"),
    ("zoom", "Ctrl+Shift+Enter"),
    ("focus-left", "Ctrl+Shift+Left"),
    ("focus-right", "Ctrl+Shift+Right"),
    ("focus-up", "Ctrl+Shift+Up"),
    ("focus-down", "Ctrl+Shift+Down"),
    ("resize-left", "Ctrl+Alt+Left"),
    ("resize-right", "Ctrl+Alt+Right"),
    ("resize-up", "Ctrl+Alt+Up"),
    ("resize-down", "Ctrl+Alt+Down"),
    ("new-window", "Ctrl+Shift+N"),
    ("palette", "Ctrl+Shift+P"),
    ("page-history", "Ctrl+Shift+H"),
    ("page-settings", "Ctrl+,"),
    ("full-screen", "F11"),
    ("tmux-keys", "Ctrl+B"),
];

/// As in Windows Terminal, where Ctrl+C and Ctrl+V copy and paste. What it
/// has no key for keeps the Linux one.
const WINDOWS: &[(&str, &str)] = &[
    ("copy", "Ctrl+C, Ctrl+Shift+C, Ctrl+Insert"),
    ("paste", "Ctrl+V, Ctrl+Shift+V, Shift+Insert"),
    ("select-all", "Ctrl+Shift+A"),
    ("find", "Ctrl+Shift+F"),
    ("larger", "Ctrl+Plus, Ctrl+=, Ctrl+Shift+Plus, Ctrl+Shift+="),
    ("smaller", "Ctrl+Minus"),
    ("normal-size", "Ctrl+0"),
    ("scroll-up", "Ctrl+Shift+PageUp, Shift+PageUp"),
    ("scroll-down", "Ctrl+Shift+PageDown, Shift+PageDown"),
    ("previous-command", "Ctrl+Shift+Up"),
    ("next-command", "Ctrl+Shift+Down"),
    ("new-tab", "Ctrl+Shift+T"),
    ("close-tab", "Ctrl+Shift+W"),
    ("reopen-tab", "Ctrl+Shift+U"),
    ("duplicate-tab", "Ctrl+Shift+D"),
    ("next-tab", "Ctrl+Tab, Ctrl+PageDown"),
    ("previous-tab", "Ctrl+Shift+Tab, Ctrl+PageUp"),
    ("tab-1", "Ctrl+Alt+1"),
    ("tab-2", "Ctrl+Alt+2"),
    ("tab-3", "Ctrl+Alt+3"),
    ("tab-4", "Ctrl+Alt+4"),
    ("tab-5", "Ctrl+Alt+5"),
    ("tab-6", "Ctrl+Alt+6"),
    ("tab-7", "Ctrl+Alt+7"),
    ("tab-8", "Ctrl+Alt+8"),
    ("tab-9", "Ctrl+Alt+9"),
    ("split-right", "Alt+Shift+Plus, Alt+Shift+="),
    ("split-down", "Alt+Shift+Minus"),
    ("close-pane", "Ctrl+Shift+Q"),
    ("zoom", "Ctrl+Shift+Enter"),
    ("focus-left", "Alt+Left"),
    ("focus-right", "Alt+Right"),
    ("focus-up", "Alt+Up"),
    ("focus-down", "Alt+Down"),
    ("resize-left", "Alt+Shift+Left"),
    ("resize-right", "Alt+Shift+Right"),
    ("resize-up", "Alt+Shift+Up"),
    ("resize-down", "Alt+Shift+Down"),
    ("new-window", "Ctrl+Shift+N"),
    ("palette", "Ctrl+Shift+P"),
    ("page-history", "Ctrl+Shift+H"),
    ("page-settings", "Ctrl+,"),
    ("full-screen", "F11, Alt+Enter"),
    ("quit", "Alt+F4"),
];

/// A key with what is held down for it, written like `Ctrl+Shift+T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub key: Key,
    pub mods: Modifiers,
}

const NAMED: &[(&str, Key)] = &[
    ("Enter", Key::Enter),
    ("Backspace", Key::Backspace),
    ("Delete", Key::Delete),
    ("Tab", Key::Tab),
    ("Esc", Key::Escape),
    ("Up", Key::Up),
    ("Down", Key::Down),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("Insert", Key::Insert),
    ("Space", Key::Char(' ')),
    ("Plus", Key::Char('+')),
    ("Minus", Key::Char('-')),
    ("Comma", Key::Char(',')),
];

impl Shortcut {
    pub fn new(key: Key, mods: Modifiers) -> Shortcut {
        // "T" with and without Shift is one key; Shift is in `mods`.
        let key = if let Key::Char(c) = key { Key::Char(c.to_ascii_lowercase()) } else { key };
        Shortcut { key, mods }
    }

    pub fn parse(text: &str) -> Option<Shortcut> {
        let mut mods = Modifiers::none();
        let mut rest = text.trim();
        loop {
            let (held, after) = rest.split_once('+').filter(|(_, after)| !after.is_empty()).unwrap_or(("", rest));
            match held.to_ascii_lowercase().as_str() {
                "ctrl" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "shift" => mods.shift = true,
                _ => break,
            }
            rest = after;
        }
        let key = if let Some((_, k)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(rest)) {
            *k
        } else if let Some(n) = rest.strip_prefix(['F', 'f']).and_then(|n| n.parse::<u8>().ok()) {
            Key::Function(Some(n).filter(|n| (1..=12).contains(n))?)
        } else {
            let mut chars = rest.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Key::Char(c),
                _ => return None,
            }
        };
        Some(Shortcut::new(key, mods))
    }

    /// Why this can't be a shortcut at all: the shell would lose a key that
    /// is needed to type or to stop a program.
    pub fn refused(&self, action: &str) -> Option<Refusal> {
        let m = self.mods;
        let types = matches!(self.key, Key::Char(_)) && !m.ctrl && !m.alt;
        let edits = m.is_none() && !matches!(self.key, Key::Char(_) | Key::Function(_));
        if types || edits {
            return Some(Refusal::Typing);
        }
        // Copy only takes it while text is selected.
        if *self == Shortcut::new(Key::Char('c'), Modifiers::ctrl()) && action != "copy" {
            return Some(Refusal::StopsPrograms);
        }
        None
    }

    /// Do the shell and editors have a use for this key, which they'd lose?
    pub fn used_by_shell(&self) -> bool {
        matches!(self.key, Key::Char(c) if c.is_ascii_alphabetic()) && self.mods == Modifiers::ctrl()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It types something.
    Typing,
    /// Ctrl+C.
    StopsPrograms,
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [(self.mods.ctrl, "Ctrl+"), (self.mods.alt, "Alt+"), (self.mods.shift, "Shift+")] {
            if held {
                f.write_str(name)?;
            }
        }
        match self.key {
            // Read as signs, except where the sign would vanish.
            Key::Char(',') => f.write_str(","),
            Key::Function(n) => write!(f, "F{n}"),
            key => match NAMED.iter().find(|(_, k)| *k == key) {
                Some((name, _)) => f.write_str(name),
                None => match key {
                    Key::Char(c) => write!(f, "{}", c.to_uppercase()),
                    _ => Ok(()),
                },
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Linux,
    Windows,
}

impl Style {
    pub const ALL: [Style; 2] = [Style::Linux, Style::Windows];

    /// How it's written in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Style::Linux => "linux",
            Style::Windows => "windows",
        }
    }

    pub fn from_id(id: &str) -> Option<Style> {
        Style::ALL.into_iter().find(|s| s.id() == id)
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Style::Linux => LINUX,
            Style::Windows => WINDOWS,
        }
    }
}

/// What a person changed about a style: action to its keys, as text. Only
/// the differences, so an action added later has its usual key.
pub type Changes = BTreeMap<String, Vec<String>>;

/// The shortcuts in use.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shortcuts {
    keys: BTreeMap<&'static str, Vec<Shortcut>>,
}

fn action_id(id: &str) -> Option<&'static str> {
    ACTIONS.iter().map(|a| a.1).find(|a| *a == id)
}

impl Shortcuts {
    pub fn new(style: Style, changes: &Changes) -> Shortcuts {
        let mut out = Shortcuts::default();
        for (id, keys) in style.table() {
            out.keys.insert(id, keys.split(", ").filter_map(Shortcut::parse).collect());
        }
        for (id, keys) in changes {
            let Some(id) = action_id(id) else { continue };
            // The settings file can be edited by hand.
            let keys: Vec<Shortcut> = keys.iter().filter_map(|k| Shortcut::parse(k)).filter(|k| k.refused(id).is_none()).collect();
            // A key means one thing: what was changed wins over the style.
            for (_, theirs) in out.keys.iter_mut().filter(|(other, _)| !changes.contains_key(**other)) {
                theirs.retain(|k| !keys.contains(k));
            }
            out.keys.insert(id, keys);
        }
        out
    }

    /// The action a key press stands for.
    pub fn action(&self, key: Key, mods: Modifiers) -> Option<&'static str> {
        let pressed = Shortcut::new(key, mods);
        self.keys.iter().find(|(_, keys)| keys.contains(&pressed)).map(|(id, _)| *id)
    }

    pub fn of(&self, action: &str) -> &[Shortcut] {
        self.keys.get(action).map(Vec::as_slice).unwrap_or_default()
    }

    /// The key to show beside an action's name, or nothing.
    pub fn text(&self, action: &str) -> String {
        self.of(action).first().map(Shortcut::to_string).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> Shortcut {
        Shortcut::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn both_styles_are_well_formed() {
        for style in Style::ALL {
            let mut seen: Vec<(Shortcut, &str)> = Vec::new();
            for (id, keys) in style.table() {
                assert!(action_id(id).is_some(), "{id} is no action");
                for text in keys.split(", ") {
                    let k = key(text);
                    assert_eq!(k.to_string(), text, "{style:?}");
                    assert_eq!(k.refused(id), None, "{text}");
                    assert!(!seen.iter().any(|(s, _)| *s == k), "{style:?}: {text} is for two things");
                    seen.push((k, id));
                }
            }
        }
        let ids: std::collections::BTreeSet<_> = ACTIONS.iter().map(|a| a.1).collect();
        assert_eq!(ids.len(), ACTIONS.len());
    }

    #[test]
    fn linux_leaves_plain_ctrl_letters_to_the_shell() {
        let linux = Shortcuts::new(Style::Linux, &Changes::new());
        for c in ('a'..='z').filter(|c| *c != 'b') {
            assert_eq!(linux.action(Key::Char(c), Modifiers::ctrl()), None, "Ctrl+{c}");
        }
        let windows = Shortcuts::new(Style::Windows, &Changes::new());
        assert_eq!(windows.action(Key::Char('c'), Modifiers::ctrl()), Some("copy"));
        assert_eq!(windows.action(Key::Char('v'), Modifiers::ctrl()), Some("paste"));
        assert_eq!(windows.action(Key::Char('b'), Modifiers::ctrl()), None);
    }

    #[test]
    fn shortcuts_are_read_the_way_they_are_shown() {
        for text in ["Ctrl+Shift+T", "Alt+1", "F11", "Ctrl+,", "Ctrl+Plus", "Ctrl+Minus", "Ctrl+Alt+Left", "Ctrl+Space", "Ctrl+Shift+É"] {
            assert_eq!(key(text).to_string(), text);
        }
        assert_eq!(key("ctrl+shift+t"), key("Ctrl+Shift+T"));
        assert_eq!(key("Ctrl++"), key("Ctrl+Plus"));
        for bad in ["", "Ctrl+", "Ctrl+Foo", "F13", "Super+T"] {
            assert_eq!(Shortcut::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_change_takes_the_key_from_what_had_it() {
        let changes = Changes::from([("find".to_string(), vec!["Ctrl+Shift+T".to_string()]), ("zoom".to_string(), vec![]), ("gone-action".to_string(), vec!["F5".to_string()])]);
        let s = Shortcuts::new(Style::Linux, &changes);
        assert_eq!(s.action(Key::Char('T'), Modifiers { ctrl: true, shift: true, alt: false }), Some("find"));
        assert!(s.of("new-tab").is_empty() && s.of("zoom").is_empty());
        assert_eq!(s.text("split-right"), "Ctrl+Shift+D", "the rest keeps its key");
        assert_eq!(s.action(Key::Function(5), Modifiers::none()), None);
    }

    #[test]
    fn keys_needed_for_typing_are_refused() {
        for text in ["A", "Shift+A", "Enter", "Tab", "Up", "Space", "Backspace"] {
            assert_eq!(key(text).refused("find"), Some(Refusal::Typing), "{text}");
        }
        assert_eq!(key("Ctrl+C").refused("find"), Some(Refusal::StopsPrograms));
        assert_eq!(key("Ctrl+C").refused("copy"), None);
        assert_eq!(key("F5").refused("find"), None);
        assert!(key("Ctrl+W").used_by_shell() && !key("Ctrl+Shift+W").used_by_shell());
        // Also when written into the file by hand.
        let changes = Changes::from([("find".to_string(), vec!["Ctrl+C".to_string(), "x".to_string()])]);
        assert!(Shortcuts::new(Style::Linux, &changes).of("find").is_empty());
    }
}
