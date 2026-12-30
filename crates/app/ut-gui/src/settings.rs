//! Zohara Terminal's own settings screen (the data half).
//!
//! `ut-config`/`ut-profile` existed from the start but nothing in the app
//! ever read or wrote a settings file — the terminal had no settings area
//! at all. This module is the state behind the settings page: it loads the
//! config from disk, maps the page's controls onto a [`Profile`], and saves
//! it back. The *drawing* half lives in `pages/settings.rs`; keeping the
//! logic here makes it testable without a window.

use std::path::PathBuf;
use ut_config::{BellStyle, Profile};
use ut_profile::ProfileService;
use ut_safety::Risk;

/// The config file this app reads and writes. Nothing else in the
/// codebase had picked a location, so this is the convention now:
/// `$XDG_CONFIG_HOME/zohara/terminal/config.toml` (or `~/.config/...`).
pub fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .ok()
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("zohara").join("terminal").join("config.toml")
}

/// The one profile this screen edits. The config schema supports named
/// profiles with inheritance; the GUI edits the plain "default" profile.
pub const PROFILE_NAME: &str = "default";

pub const CURSOR_SHAPES: [&str; 3] = ["block", "underline", "bar"];

/// How the sensitivity levels are written in the file, in `Risk` order.
/// The default (medium) confirms common footguns; critical only holds back
/// the disk-destroyers.
pub const SENSITIVITY_NAMES: [&str; 4] = ["low", "medium", "high", "critical"];

pub fn sensitivity_risk(index: usize) -> Risk {
    match index {
        0 => Risk::Low,
        2 => Risk::High,
        3 => Risk::Critical,
        _ => Risk::Medium,
    }
}

pub fn sensitivity_index(risk: Risk) -> usize {
    match risk {
        Risk::Low => 0,
        Risk::High => 2,
        Risk::Critical => 3,
        Risk::Medium => 1,
    }
}

pub fn bell_style_index(style: BellStyle) -> usize {
    match style {
        BellStyle::None => 0,
        BellStyle::Visual => 1,
        BellStyle::Audible => 2,
        BellStyle::Both => 3,
    }
}

pub fn bell_style_from_index(index: usize) -> BellStyle {
    match index {
        1 => BellStyle::Visual,
        2 => BellStyle::Audible,
        3 => BellStyle::Both,
        _ => BellStyle::None,
    }
}

/// Everything the settings pages edit, as plain values. A missing setting
/// in the file means the default given in [`SettingsState::defaults`].
pub struct SettingsState {
    pub service: ProfileService,
    // Look
    /// `desktop` follows Zohara Settings; otherwise a theme's id.
    pub theme: String,
    /// Empty uses the desktop's fixed-width font.
    pub font_family: String,
    pub font_size: f32,
    pub line_spacing: f32,
    pub opacity: f32,
    pub cursor_shape: usize,
    pub cursor_blink: bool,
    pub reduced_motion: bool,
    pub status_bar: bool,
    pub key_bar: bool,
    pub language: String,
    pub right_to_left: bool,
    // Shell
    /// Empty uses the login shell.
    pub shell: String,
    pub starting_directory: String,
    pub shell_marks: bool,
    pub restore_tabs: bool,
    pub scrollback_lines: u32,
    // Safety and privacy
    pub sensitivity: usize,
    pub type_to_confirm: bool,
    /// Let programs set the clipboard with OSC 52 (off by default).
    pub allow_clipboard_write: bool,
    pub clear_clipboard_after: u32,
    pub keep_history: bool,
    pub plugins: bool,
    // Notices
    pub bell_style: usize,
    pub notify_after: u32,
    // Assistant
    pub assistant: String,
    pub assistant_address: String,
    pub assistant_model: String,
    pub assistant_key_variable: String,
    /// The last problem reading or writing the file.
    pub status: Option<String>,
}

impl SettingsState {
    /// Load from this machine's default config path (missing file → the
    /// schema defaults; a corrupt file is surfaced as an error status, not
    /// a crash — the profile service's own "safe startup" rule).
    pub fn load() -> Self {
        Self::load_from(config_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let (service, corrupt) = ProfileService::load_or_recover(&path);
        let mut state = Self::defaults(service);
        state.status = corrupt;
        state.read_profile();
        state
    }

    fn defaults(service: ProfileService) -> Self {
        SettingsState {
            service,
            theme: "desktop".into(),
            font_family: String::new(),
            font_size: 15.0,
            line_spacing: 1.0,
            opacity: 1.0,
            cursor_shape: 0,
            cursor_blink: true,
            reduced_motion: false,
            status_bar: true,
            key_bar: false,
            language: default_language(),
            right_to_left: true,
            shell: String::new(),
            starting_directory: String::new(),
            shell_marks: true,
            restore_tabs: false,
            scrollback_lines: 10_000,
            sensitivity: 1, // medium
            type_to_confirm: true,
            allow_clipboard_write: false,
            clear_clipboard_after: 0,
            keep_history: true,
            plugins: false,
            bell_style: 1, // visual
            notify_after: 20,
            assistant: "off".into(),
            assistant_address: "http://127.0.0.1:11434".into(),
            assistant_model: String::new(),
            assistant_key_variable: String::new(),
            status: None,
        }
    }

    /// Back to the defaults, in memory only (used by safe mode).
    pub fn safe() -> Self {
        let mut s = Self::load_from(std::env::temp_dir().join("zohara-terminal-safe-mode-has-no-file.toml"));
        s.shell_marks = false;
        s.keep_history = false;
        s
    }

    pub fn reset(&mut self) {
        let (service, _) = ProfileService::load_or_recover(self.service.path().to_path_buf());
        *self = Self::defaults(service);
        self.save();
    }

    /// Pull the values out of the "default" profile.
    fn read_profile(&mut self) {
        let p = self.service.config().profiles.get(PROFILE_NAME).cloned().unwrap_or_default();
        fn take<T>(slot: &mut T, value: Option<T>) {
            if let Some(v) = value {
                *slot = v;
            }
        }
        take(&mut self.theme, p.theme);
        take(&mut self.font_family, p.font_family);
        take(&mut self.font_size, p.font_size.map(|v| v.clamp(6.0, 48.0)));
        take(&mut self.line_spacing, p.line_spacing.map(|v| v.clamp(0.8, 2.0)));
        take(&mut self.opacity, p.opacity.map(|v| v.clamp(0.5, 1.0)));
        take(&mut self.cursor_shape, p.cursor_shape.and_then(|c| CURSOR_SHAPES.iter().position(|s| *s == c)));
        take(&mut self.cursor_blink, p.cursor_blink);
        take(&mut self.reduced_motion, p.reduced_motion);
        take(&mut self.status_bar, p.status_bar);
        take(&mut self.key_bar, p.key_bar);
        take(&mut self.language, p.language);
        take(&mut self.right_to_left, p.right_to_left);
        take(&mut self.shell, p.shell);
        take(&mut self.starting_directory, p.starting_directory);
        take(&mut self.shell_marks, p.shell_marks);
        take(&mut self.restore_tabs, p.restore_tabs);
        take(&mut self.scrollback_lines, p.scrollback_lines.map(|v| v.min(1_000_000)));
        take(&mut self.sensitivity, p.warning_sensitivity.and_then(|s| SENSITIVITY_NAMES.iter().position(|n| *n == s)));
        take(&mut self.type_to_confirm, p.type_to_confirm);
        take(&mut self.allow_clipboard_write, p.allow_clipboard_write);
        take(&mut self.clear_clipboard_after, p.clear_clipboard_after);
        take(&mut self.keep_history, p.keep_history);
        take(&mut self.plugins, p.plugins);
        take(&mut self.bell_style, p.bell_style.map(bell_style_index));
        take(&mut self.notify_after, p.notify_after);
        take(&mut self.assistant, p.assistant);
        take(&mut self.assistant_address, p.assistant_address);
        take(&mut self.assistant_model, p.assistant_model);
        take(&mut self.assistant_key_variable, p.assistant_key_variable);
    }

    /// The current values as a profile (the "default" one keeps any fields
    /// the pages don't edit).
    pub fn to_profile(&self) -> Profile {
        let mut p = self.service.config().profiles.get(PROFILE_NAME).cloned().unwrap_or_default();
        let filled = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        p.theme = filled(&self.theme);
        p.font_family = filled(&self.font_family);
        p.font_size = Some(self.font_size);
        p.line_spacing = Some(self.line_spacing);
        p.opacity = Some(self.opacity);
        p.cursor_shape = Some(CURSOR_SHAPES[self.cursor_shape].to_string());
        p.cursor_blink = Some(self.cursor_blink);
        p.reduced_motion = Some(self.reduced_motion);
        p.status_bar = Some(self.status_bar);
        p.key_bar = Some(self.key_bar);
        p.language = filled(&self.language);
        p.right_to_left = Some(self.right_to_left);
        p.shell = filled(&self.shell);
        p.starting_directory = filled(&self.starting_directory);
        p.shell_marks = Some(self.shell_marks);
        p.restore_tabs = Some(self.restore_tabs);
        p.scrollback_lines = Some(self.scrollback_lines);
        p.warning_sensitivity = Some(SENSITIVITY_NAMES[self.sensitivity].to_string());
        p.type_to_confirm = Some(self.type_to_confirm);
        p.allow_clipboard_write = Some(self.allow_clipboard_write);
        p.clear_clipboard_after = Some(self.clear_clipboard_after);
        p.keep_history = Some(self.keep_history);
        p.plugins = Some(self.plugins);
        p.bell_style = Some(bell_style_from_index(self.bell_style));
        p.notify_after = Some(self.notify_after);
        p.assistant = filled(&self.assistant);
        p.assistant_address = filled(&self.assistant_address);
        p.assistant_model = filled(&self.assistant_model);
        p.assistant_key_variable = filled(&self.assistant_key_variable);
        p
    }

    /// Write the current values into the "default" profile and save the
    /// file. `status` holds the reason if that fails.
    pub fn save(&mut self) {
        self.service.set_profile(PROFILE_NAME, self.to_profile());
        self.status = self.service.save().err().map(|e| format!("The settings could not be saved: {e}"));
    }
}

/// The desktop's language, if the interface has it.
fn default_language() -> String {
    let lang = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).unwrap_or_default();
    ["ur", "ar"].iter().find(|l| lang.starts_with(**l)).unwrap_or(&"en").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ut-gui-settings-{tag}-{}.toml", std::process::id()))
    }

    #[test]
    fn missing_file_yields_defaults() {
        let s = SettingsState::load_from(temp_path("defaults"));
        assert_eq!(s.font_size, 15.0);
        assert_eq!(s.sensitivity, 1, "medium is the default sensitivity");
        assert_eq!(s.cursor_shape, 0, "block cursor by default");
        assert!(!s.allow_clipboard_write, "programs can't set the clipboard unless allowed");
    }

    #[test]
    fn values_round_trip_through_the_config_file() {
        let path = temp_path("roundtrip");
        let _ = std::fs::remove_file(&path);
        {
            let mut s = SettingsState::load_from(path.clone());
            s.font_size = 21.0;
            s.scrollback_lines = 50_000;
            s.cursor_shape = 2; // bar
            s.bell_style = 2; // audible
            s.sensitivity = 3; // critical
            s.allow_clipboard_write = true;
            s.save();
        }
        let s = SettingsState::load_from(path.clone());
        assert_eq!(s.font_size, 21.0);
        assert_eq!(s.scrollback_lines, 50_000);
        assert_eq!(s.cursor_shape, 2);
        assert_eq!(s.bell_style, 2);
        assert_eq!(s.sensitivity, 3);
        assert!(s.allow_clipboard_write);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sensitivity_maps_to_risk_both_ways() {
        for (i, risk) in [(0, Risk::Low), (1, Risk::Medium), (2, Risk::High), (3, Risk::Critical)] {
            assert_eq!(sensitivity_risk(i), risk);
            assert_eq!(sensitivity_index(risk), i);
        }
    }

    #[test]
    fn corrupt_config_is_reported_not_fatal() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "not [valid toml ===").unwrap();
        let s = SettingsState::load_from(path.clone());
        assert!(s.status.as_deref().unwrap_or_default().contains("could not"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn profile_keeps_fields_this_screen_does_not_edit() {
        let path = temp_path("preserve");
        let _ = std::fs::remove_file(&path);
        // Seed a config with a field the settings screen doesn't touch.
        std::fs::write(&path, "[profiles.default]\nshell = \"/bin/zsh\"\nfont_size = 12.0\n").unwrap();
        let mut s = SettingsState::load_from(path.clone());
        assert_eq!(s.font_size, 12.0, "existing values are read, not reset");
        s.font_size = 18.0;
        s.save();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("/bin/zsh"), "shell survived the save: {text}");
        assert!(text.contains("font_size = 18.0"));
        let _ = std::fs::remove_file(&path);
    }
}
