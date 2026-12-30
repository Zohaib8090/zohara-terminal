//! What the desktop around this window looks like, read from the files
//! Zohara already keeps, so nothing has to be set twice:
//!
//! - `~/.config/zohara/theme.json`: the accent, background and light or
//!   dark mode picked in Zohara Settings > Personalization;
//! - `~/.config/kwinrc` (`[org.kde.kdecoration2] ButtonsOnLeft`): the side
//!   the window buttons are on, set by the same page;
//! - `~/.config/zohara/desktop.toml` (`[windows] buttons`): the same choice
//!   on Zohara's own desktop, which has no kwinrc.
//!
//! The functions take the files' text, so they can be tested without any.

use crate::{zohara_dark, zohara_light, Rgb, Theme};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonSide {
    Left,
    #[default]
    Right,
}

/// One title bar button, in the order the window draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

/// The buttons left to right. Zohara Settings (`desktop_style.rs`) puts
/// close at the outer edge on either side.
pub fn button_order(side: ButtonSide) -> [WindowButton; 3] {
    match side {
        ButtonSide::Left => [WindowButton::Close, WindowButton::Minimize, WindowButton::Maximize],
        ButtonSide::Right => [WindowButton::Minimize, WindowButton::Maximize, WindowButton::Close],
    }
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
}

/// The value of `key` in `[section]` of an ini-like file.
fn ini<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == format!("[{section}]");
        } else if inside {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == key {
                    return Some(v.trim().trim_matches('"'));
                }
            }
        }
    }
    None
}

/// Which side the close button is on. Zohara's own desktop is asked first.
pub fn button_side_from(desktop_toml: Option<&str>, kwinrc: Option<&str>) -> ButtonSide {
    if let Some(side) = desktop_toml.and_then(|t| ini(t, "windows", "buttons")) {
        return if side == "left" { ButtonSide::Left } else { ButtonSide::Right };
    }
    let list = |key| kwinrc.and_then(|t| ini(t, "org.kde.kdecoration2", key));
    let left = list("ButtonsOnLeft").unwrap_or("MS");
    let right = list("ButtonsOnRight").unwrap_or("IAX");
    if left.contains('X') && !right.contains('X') { ButtonSide::Left } else { ButtonSide::Right }
}

pub fn button_side() -> ButtonSide {
    let dir = config_dir();
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).ok();
    // kwinrc is stale on Zohara's own desktop and desktop.toml on Plasma, so
    // ask the session which one is running.
    let own = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_ascii_lowercase().contains("zohara"));
    if own {
        button_side_from(read("zohara/desktop.toml").as_deref(), None)
    } else {
        button_side_from(None, read("kwinrc").as_deref())
    }
}

/// A string value from a flat JSON object like `theme.json`.
fn json_string<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    rest.split('"').next()
}

/// Zohara's look as picked in Settings: the accent and background applied
/// to the dark or light theme they fit. `system_dark` decides in "system"
/// mode when no background was picked.
pub fn zohara_theme_from(theme_json: Option<&str>, system_dark: bool) -> Theme {
    const DARK_BG: Rgb = Rgb(0x1a, 0x1a, 0x1e);
    let text = theme_json.unwrap_or("{}");
    let picked = json_string(text, "background").and_then(Rgb::parse).filter(|b| *b != DARK_BG);
    let mode = json_string(text, "mode").unwrap_or("system");
    let dark = match mode {
        "dark" => true,
        "light" => false,
        _ => picked.map(Rgb::is_dark).unwrap_or(system_dark),
    };
    let mut theme = if dark { zohara_dark() } else { zohara_light() };
    if let Some(accent) = json_string(text, "accent").and_then(Rgb::parse) {
        // A pale accent on a light window (or a dark one on dark) can't be read as text; pull it toward the text colour.
        let mut readable = accent;
        for _ in 0..10 {
            if readable.contrast(theme.window) >= 3.0 {
                break;
            }
            readable = readable.mix(theme.window_text, 0.15);
        }
        theme.accent = readable;
        theme.selection = theme.background.mix(accent, 0.42);
    }
    if let Some(bg) = picked.filter(|b| b.is_dark() == dark) {
        theme.window = bg;
        theme.background = if dark { bg.mix(Rgb(0, 0, 0), 0.22) } else { bg.mix(Rgb(255, 255, 255), 0.6) };
    }
    theme.id = "zohara".into();
    theme.name = "Follow Zohara".into();
    theme
}

/// Dark unless KDE's colour scheme says light (its window background).
fn system_dark(kdeglobals: Option<&str>) -> bool {
    let rgb = kdeglobals.and_then(|t| ini(t, "Colors:Window", "BackgroundNormal")).and_then(|v| {
        let p: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if let [r, g, b, ..] = p[..] { Some(Rgb(r, g, b)) } else { Rgb::parse(v) }
    });
    rgb.map(Rgb::is_dark).unwrap_or(true)
}

/// The theme matching the desktop right now.
pub fn zohara_theme() -> Theme {
    let dir = config_dir();
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).ok();
    zohara_theme_from(read("zohara/theme.json").as_deref(), system_dark(read("kdeglobals").as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_follow_kwin() {
        assert_eq!(button_side_from(None, None), ButtonSide::Right);
        let left = "[Windows]\nButtonsOnLeft=nope\n[org.kde.kdecoration2]\nButtonsOnLeft=XIA\nButtonsOnRight=\n";
        assert_eq!(button_side_from(None, Some(left)), ButtonSide::Left);
        let right = "[org.kde.kdecoration2]\nButtonsOnLeft=MS\nButtonsOnRight=IAX\n";
        assert_eq!(button_side_from(None, Some(right)), ButtonSide::Right);
    }

    #[test]
    fn buttons_follow_zoharas_own_desktop() {
        assert_eq!(button_side_from(Some("[windows]\nbuttons = \"left\"\n"), None), ButtonSide::Left);
        assert_eq!(button_side_from(Some("[windows]\nbuttons = \"right\"\n"), None), ButtonSide::Right);
    }

    #[test]
    fn close_is_always_at_the_outer_edge() {
        assert_eq!(button_order(ButtonSide::Left)[0], WindowButton::Close);
        assert_eq!(button_order(ButtonSide::Right)[2], WindowButton::Close);
    }

    #[test]
    fn accent_and_background_come_from_settings() {
        let json = r##"{ "accent": "#ff8800", "background": "#0a0e17", "transparency": false, "mode": "custom" }"##;
        let t = zohara_theme_from(Some(json), false);
        assert_eq!(t.accent, Rgb(0xff, 0x88, 0));
        assert_eq!(t.window, Rgb(0x0a, 0x0e, 0x17));
        assert!(t.is_dark());
    }

    #[test]
    fn light_mode_ignores_a_dark_background() {
        let json = r##"{"accent":"#4c8dff","background":"#0a0e17","mode":"light"}"##;
        let t = zohara_theme_from(Some(json), true);
        assert!(!t.is_dark());
        assert_eq!(t.window, zohara_light().window);
    }

    #[test]
    fn no_file_follows_the_system() {
        assert!(zohara_theme_from(None, true).is_dark());
        assert!(!zohara_theme_from(None, false).is_dark());
        assert!(system_dark(Some("[Colors:Window]\nBackgroundNormal=32,35,38\n")));
        assert!(!system_dark(Some("[Colors:Window]\nBackgroundNormal=239,240,241\n")));
    }

    #[test]
    fn a_hard_to_read_accent_is_pulled_toward_the_text() {
        let t = zohara_theme_from(Some(r##"{"accent":"#ffffcc","mode":"light"}"##), true);
        assert!(t.accent.contrast(t.window) >= 3.0);
    }
}
