//! The settings and the history in the text version: a list over the panes.
//! State and keys here, drawing in `ui.rs`.
//!
//! The settings are the desktop window's own file. It is read again before
//! each change, so what was changed there meanwhile stays.

use crate::{App, Options};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use ut_config::Profile;
use ut_history::store::{Opened, Store};
use ut_input::Key;
use ut_profile::ProfileService;
use ut_system::recovery::{self, Item};

/// The profile both front ends edit.
const PROFILE: &str = "default";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Setting {
    Shell,
    Folder,
    Marks,
    Lines,
    Asks,
    TypeYes,
    Clipboard,
    History,
}

const SETTINGS: [(Setting, &str); 8] = [
    (Setting::Shell, "Shell for new tabs"),
    (Setting::Folder, "Start in this folder"),
    (Setting::Marks, "Mark where each command begins and ends"),
    (Setting::Lines, "Lines kept to scroll back to"),
    (Setting::Asks, "Ask before a command that"),
    (Setting::TypeYes, "Type \"yes\" for the most destructive ones"),
    (Setting::Clipboard, "Let programs copy to the clipboard"),
    (Setting::History, "Keep a history of my commands"),
];
const LINES: [u32; 3] = [1_000, 10_000, 100_000];
const ASKS: [(&str, &str); 4] =
    [("low", "could be risky at all"), ("medium", "is a common mistake"), ("high", "can destroy files"), ("critical", "can destroy a whole disk")];

#[derive(Debug)]
pub enum Panel {
    Settings { at: usize, profile: Box<Profile>, typing: Option<String>, problem: Option<String> },
    History { at: usize, query: String },
    /// For when the desktop won't start. `findings` fills in when known.
    Recovery { at: usize, items: Vec<Item>, findings: Arc<Mutex<Option<Vec<String>>>> },
    /// The history's file has a password.
    Unlock { password: String, problem: Option<String> },
}

/// What the terminal around the app has to do after a key.
#[derive(Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// The settings changed; carry over what the front end itself uses.
    Settings,
}

fn read_profile() -> (ProfileService, Profile, Option<String>) {
    let (service, problem) = ProfileService::load_or_recover(ut_profile::config_path());
    let profile = service.config().profiles.get(PROFILE).cloned().unwrap_or_default();
    (service, profile, problem)
}

pub fn settings() -> Panel {
    let (_, profile, problem) = read_profile();
    Panel::Settings { at: 0, profile: Box::new(profile), typing: None, problem }
}

/// Look for what's wrong in the background: on a sick computer that can take
/// long, and the repairs shouldn't wait for it.
pub fn recovery() -> Panel {
    let findings = Arc::new(Mutex::new(None));
    let found = findings.clone();
    std::thread::spawn(move || {
        let result = recovery::findings();
        *found.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
    });
    let mut items = recovery::items(&ut_profile::data_dir());
    // Restarting comes last.
    let mut done = items.split_off(items.iter().position(|i| i.group == "Done").unwrap_or(items.len()));
    // Its own settings can be what's broken, too.
    let config = ut_profile::config_path();
    if let Some(path) = config.to_str().filter(|_| config.is_file()) {
        let path = ut_links::shell_quote(path);
        items.push(Item { group: "This terminal", name: "Put its settings aside".into(), command: format!("mv -v {path} {path}.old") });
    }
    items.push(Item { group: "This terminal", name: "Save a report for asking for help".into(), command: REPORT.into() });
    items.append(&mut done);
    Panel::Recovery { at: 0, items, findings }
}

/// How a terminal for repairs starts: nothing of the user's own setup is
/// read, since that may be what's broken.
pub fn recovery_options() -> Options {
    let usual = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
    let path = std::env::var("PATH").map(|p| format!("{p}:{usual}")).unwrap_or_else(|_| usual.into());
    let env = [("PATH", path.as_str()), ("PS1", "recovery $PWD $ "), ("ENV", ""), ("HISTFILE", "/dev/null")];
    Options {
        shell: Some("/bin/sh".into()),
        env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        type_to_confirm: true,
        ..Options::default()
    }
}

/// Not a command for the shell: the panel does it itself.
const REPORT: &str = "report";

/// The report, in the home folder. Returns what to tell the user.
fn save_report() -> String {
    let text = ut_system::report::build(&[("Version".into(), env!("CARGO_PKG_VERSION").into()), ("Mode".into(), "recovery".into())]);
    let folder = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
    let file = folder.join("zohara-support-report.txt");
    match ut_history::store::write_private(&file, text.as_bytes()) {
        Ok(()) => format!("Saved as {}", file.display()),
        Err(e) => format!("It could not be saved: {e}"),
    }
}

/// The history, or the question for its password.
pub fn history(app: &App) -> Panel {
    if app.history.is_none() && matches!(Store::open(history_file()), Ok(Opened::Locked(_))) {
        Panel::Unlock { password: String::new(), problem: None }
    } else {
        Panel::History { at: 0, query: String::new() }
    }
}

pub fn history_file() -> PathBuf {
    ut_profile::data_dir().join("history")
}

/// Start with what the settings file says. The history opens too, unless
/// it's turned off or has a password. Returns something to tell the user.
pub fn begin(app: &mut App, profile: &Profile) -> Option<String> {
    app.history = None;
    if !profile.keep_history.unwrap_or(true) {
        return None;
    }
    match Store::open(history_file()) {
        Ok(Opened::Ready(s)) => app.history = Some(s),
        Ok(Opened::Locked(_)) => return Some("Your history is locked. Ctrl+B then h asks for its password.".into()),
        Err(e) => return Some(format!("The history could not be opened: {e}")),
    }
    None
}

/// The options a profile asks for, with the log the front ends share.
pub fn options(profile: &Profile) -> Options {
    let log = ut_profile::data_dir().join("confirmed-commands.log");
    Options { audit_log: profile.keep_history.unwrap_or(true).then_some(log), ..Options::from_profile(profile) }
}

/// The commands a search finds, newest first, each once.
pub fn found(app: &App, query: &str) -> Vec<(String, bool)> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let mut seen = std::collections::HashSet::new();
    let all = app.history.iter().flat_map(|h| h.history.all().iter().rev());
    all.filter(|e| !e.private && words.iter().all(|w| e.command.to_lowercase().contains(w.as_str())))
        .filter(|e| seen.insert(e.command.as_str()))
        .take(500)
        .map(|e| (e.command.clone(), e.favorite))
        .collect()
}

impl Panel {
    /// The settings as lines: name and value.
    pub fn lines(profile: &Profile) -> Vec<(&'static str, String)> {
        let yes = |on: bool| if on { "yes" } else { "no" }.to_string();
        let filled = |s: &Option<String>, usual: &str| s.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| usual.into());
        let value = |s: &Setting| match s {
            Setting::Shell => filled(&profile.shell, "the one of my account"),
            Setting::Folder => filled(&profile.starting_directory, "where I am"),
            Setting::Marks => yes(profile.shell_marks.unwrap_or(true)),
            Setting::Lines => profile.scrollback_lines.unwrap_or(10_000).to_string(),
            Setting::Asks => ASKS[asks(profile)].1.into(),
            Setting::TypeYes => yes(profile.type_to_confirm.unwrap_or(true)),
            Setting::Clipboard => yes(profile.allow_clipboard_write.unwrap_or(false)),
            Setting::History => yes(profile.keep_history.unwrap_or(true)),
        };
        SETTINGS.iter().map(|(s, name)| (*name, value(s))).collect()
    }
}

fn asks(p: &Profile) -> usize {
    ASKS.iter().position(|(id, _)| p.warning_sensitivity.as_deref() == Some(*id)).unwrap_or(1)
}

/// `at` moved by one within `count`.
fn step(at: usize, count: usize, forward: bool) -> usize {
    if forward {
        (at + 1).min(count.saturating_sub(1))
    } else {
        at.saturating_sub(1)
    }
}

/// The next of a round of choices.
fn turn(at: usize, count: usize, forward: bool) -> usize {
    (at + if forward { 1 } else { count - 1 }) % count
}

fn change(p: &mut Profile, setting: Setting, forward: bool) {
    match setting {
        Setting::Shell => {
            let shells: Vec<Option<String>> = std::iter::once(None).chain(ut_shell::installed().into_iter().map(Some)).collect();
            let now = shells.iter().position(|s| *s == p.shell).unwrap_or(0);
            p.shell = shells[turn(now, shells.len(), forward)].clone();
        }
        Setting::Folder => {}
        Setting::Marks => p.shell_marks = Some(!p.shell_marks.unwrap_or(true)),
        Setting::Lines => {
            let now = LINES.iter().position(|l| Some(*l) == p.scrollback_lines).unwrap_or(1);
            p.scrollback_lines = Some(LINES[turn(now, LINES.len(), forward)]);
        }
        Setting::Asks => p.warning_sensitivity = Some(ASKS[turn(asks(p), ASKS.len(), forward)].0.into()),
        Setting::TypeYes => p.type_to_confirm = Some(!p.type_to_confirm.unwrap_or(true)),
        Setting::Clipboard => p.allow_clipboard_write = Some(!p.allow_clipboard_write.unwrap_or(false)),
        Setting::History => p.keep_history = Some(!p.keep_history.unwrap_or(true)),
    }
}

impl App {
    /// A key while a panel is open.
    pub fn panel_key(&mut self, key: Key) -> After {
        let Some(mut panel) = self.panel.take() else { return After::Nothing };
        let (keep, after) = match &mut panel {
            Panel::Settings { at, profile, typing, problem } => self.settings_key(key, at, profile, typing, problem),
            Panel::History { at, query } => (self.history_key(key, at, query), After::Nothing),
            Panel::Recovery { at, items, .. } => (self.recovery_key(key, at, items), After::Nothing),
            Panel::Unlock { password, problem } => {
                let done = match key {
                    Key::Escape => return After::Nothing,
                    Key::Char(c) => {
                        password.push(c);
                        false
                    }
                    Key::Backspace => {
                        password.pop();
                        false
                    }
                    Key::Enter => match Store::unlock(history_file(), password) {
                        Ok(s) => {
                            self.history = Some(s);
                            true
                        }
                        Err(e) => {
                            password.clear();
                            *problem = Some(e);
                            false
                        }
                    },
                    _ => false,
                };
                if done {
                    panel = Panel::History { at: 0, query: String::new() };
                }
                (true, After::Nothing)
            }
        };
        if keep {
            self.panel = Some(panel);
        }
        after
    }

    fn settings_key(&mut self, key: Key, at: &mut usize, profile: &mut Profile, typing: &mut Option<String>, problem: &mut Option<String>) -> (bool, After) {
        let setting = SETTINGS[*at].0;
        let change: Box<dyn FnOnce(&mut Profile)> = match (key, typing.as_mut()) {
            (Key::Escape, Some(_)) => {
                *typing = None;
                return (true, After::Nothing);
            }
            (Key::Char(c), Some(text)) => {
                text.push(c);
                return (true, After::Nothing);
            }
            (Key::Backspace, Some(text)) => {
                text.pop();
                return (true, After::Nothing);
            }
            (Key::Enter, Some(_)) => {
                let folder = typing.take().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
                Box::new(move |p| p.starting_directory = folder)
            }
            (_, Some(_)) => return (true, After::Nothing),
            (Key::Escape | Key::Char('q'), None) => return (false, After::Nothing),
            (Key::Up, None) => {
                *at = step(*at, SETTINGS.len(), false);
                return (true, After::Nothing);
            }
            (Key::Down, None) => {
                *at = step(*at, SETTINGS.len(), true);
                return (true, After::Nothing);
            }
            (Key::Enter, None) if setting == Setting::Folder => {
                *typing = Some(profile.starting_directory.clone().unwrap_or_default());
                return (true, After::Nothing);
            }
            (Key::Enter | Key::Right | Key::Char(' '), None) if setting != Setting::Folder => Box::new(move |p| change(p, setting, true)),
            (Key::Left, None) if setting != Setting::Folder => Box::new(move |p| change(p, setting, false)),
            _ => return (true, After::Nothing),
        };
        let (mut service, mut fresh, broken) = read_profile();
        // A file that can't be read is left for its owner to mend.
        if broken.is_some() {
            *problem = broken;
            return (true, After::Nothing);
        }
        change(&mut fresh);
        service.set_profile(PROFILE, fresh.clone());
        *problem = service.save().err().map(|e| format!("The settings could not be saved: {e}"));
        *profile = fresh;
        let folder = self.options.folder.clone();
        let mut options = options(profile);
        options.folder = options.folder.or(folder);
        self.apply_options(options);
        if setting == Setting::History {
            if let Some(words) = begin(self, profile) {
                *problem = Some(words);
            }
        }
        (true, After::Settings)
    }

    /// Returns whether the panel stays open.
    fn recovery_key(&mut self, key: Key, at: &mut usize, items: &[Item]) -> bool {
        match key {
            Key::Up => *at = step(*at, items.len(), false),
            Key::Down => *at = step(*at, items.len(), true),
            Key::PageUp => *at = at.saturating_sub(10),
            Key::PageDown => *at = (*at + 10).min(items.len().saturating_sub(1)),
            Key::Escape | Key::Char('q') => return false,
            Key::Enter => {
                let Some(item) = items.get(*at) else { return true };
                let say = if item.command == REPORT {
                    save_report()
                } else {
                    match self.type_command(&item.command, false) {
                        Ok(()) => "Enter runs it, Ctrl+U clears it. Ctrl+B then r brings the list back.".into(),
                        Err(why) => format!("It can't be typed now: {why}"),
                    }
                };
                self.events.push(crate::Event::Notice(say));
                return item.command == REPORT;
            }
            _ => {}
        }
        true
    }

    /// Returns whether the panel stays open.
    fn history_key(&mut self, key: Key, at: &mut usize, query: &mut String) -> bool {
        let list = found(self, query);
        let chosen = list.get(*at).cloned();
        let result = match (key, chosen) {
            (Key::Escape, _) => return false,
            (Key::Up, _) => {
                *at = step(*at, list.len(), false);
                return true;
            }
            (Key::Down, _) => {
                *at = step(*at, list.len(), true);
                return true;
            }
            (Key::Char(c), _) => {
                query.push(c);
                *at = 0;
                return true;
            }
            (Key::Backspace, _) => {
                query.pop();
                *at = 0;
                return true;
            }
            // Onto the command line only: Enter there runs it, checked.
            (Key::Enter, Some((command, _))) => {
                if let Err(why) = self.type_command(&command, false) {
                    self.events.push(crate::Event::Notice(format!("It can't be typed now: {why}")));
                }
                return false;
            }
            (Key::Delete, Some((command, _))) => self.history.as_mut().map(|h| h.forget(&command)),
            (Key::Tab, Some((command, on))) => self.history.as_mut().map(|h| h.star(&command, !on)),
            _ => return true,
        };
        if let Some(Err(e)) = result {
            self.events.push(crate::Event::Notice(format!("The history could not be saved: {e}")));
        }
        *at = (*at).min(found(self, query).len().saturating_sub(1));
        true
    }
}
