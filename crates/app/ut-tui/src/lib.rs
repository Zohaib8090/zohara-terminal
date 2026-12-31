//! `ut-tui`: an interactive, terminal-hosted multiplexer UI.
//!
//! This is the "toolkit chosen for now" front end referenced by `ut-input`/
//! `ut-renderer`/`ut-ui`'s doc comments: real split panes (via `ut-ui`'s
//! layout tree), each a real shell (via `ut-session::Pane`), rendered with
//! [ratatui](https://ratatui.rs) into whatever terminal `ut-tui` itself
//! runs in. It directly implements Section 13 "Multiplexing and
//! persistence" (named panes, split/zoom/close) as a real, usable program
//! — not the eventual native-windowed GUI (still future work), but the
//! same `core`/`services` stack that GUI would sit on.
//!
//! # Command safety on a raw PTY (read this before extending input handling)
//!
//! A real terminal doesn't parse the bytes it sends — the shell's own line
//! editor (readline/ZLE) owns the command line, and arrow-key history
//! recall, tab completion, and multi-line constructs all happen *inside*
//! the child process, invisibly to us. So [`App`]'s `pending_line` tracking
//! (below) is a **best-effort local echo of what we think is on the
//! line**, built by watching typed/backspaced characters since the last
//! Enter. It is run through `ut-safety` on Enter and can hold back a
//! destructive-looking line for confirmation. Where the echo can't be
//! trusted — any key that mutates the shell's buffer invisibly (history
//! recall, Tab, Ctrl+R, Ctrl+W, Delete, Alt bindings) — the pane is marked
//! *desynced* and Enter requires an explicit confirmation
//! ([`PromptState::ConfirmingUnknown`]) rather than being analyzed against
//! a stale guess; Enter's byte-identical aliases Ctrl+M/Ctrl+J go through
//! the same gate; and cancelling a confirmation erases the line in the
//! shell too (Ctrl+U), so "n" really cancels. This is still not a
//! substitute for real shell integration (a preexec/precmd hook) — that
//! remains future work, noted in the spec's beginner-mode
//! "Destructive-command warnings" section.

//! # Dynamic plugins (read before extending this integration)
//!
//! `App::load_plugins_from_dir` loads `<name>.so` + `<name>.manifest.json`
//! pairs through `ut-plugin-loader::load_verified` — nothing runs unless
//! its artifact hash and signature check out against a key `App::
//! trust_plugin_publisher` was told to trust. A loaded plugin sees every
//! command right after this app's own safety gate decides to forward it
//! (`notify_plugins_of_command`), and every raw output chunk via
//! `pump_all`. It can never cause a command to run, even via
//! `PluginAction::RunCommand` — dynamic plugins have no `PluginContext`
//! and no write-access grant in this version (see `ut-plugin-loader`'s
//! module docs for why), so every action besides `ShowMessage` is logged
//! to `plugin_messages` as a suggestion, not executed.

pub mod find;
pub mod gate;
pub mod process;
mod render;
pub mod runner;
pub mod snapshot;
mod ui;

pub use render::{grid_to_text, pane_border_style, terminal_to_text};
pub use ui::{draw, fit_panes, pane_areas, panes_area};

use find::Find;
use runner::{Next, Runner};
use snapshot::{PaneSnapshot, Snapshot, TabSnapshot};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ut_grid::{Block, MouseMode, SelectionKind, ShellState, Terminal as GridTerminal};
use ut_history::{store::Store, HistoryEntry};
use ut_input::{bracket_paste, encode, encode_mouse, sanitize_paste, EncodeModes, Key, Modifiers, MouseAction, MouseButton};
use ut_plugin_api::PluginAction;
use ut_plugin_loader::LoadedPlugin;
use ut_plugin_signing::{Keyring, SignedManifest};
use ut_safety::{PrivilegeContext, Report, Risk};
use ut_session::{Pane, SpawnOptions, Tab};
use ut_ui::{Direction as SplitDirection, Divider, Layout, LayoutState, Preset, Rect as URect, Side};

/// What the UI should currently show for the active pane's input line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PromptState {
    #[default]
    Normal,
    /// A destructive-looking command is being held back; show `report` and
    /// wait for the user to confirm (send anyway) or cancel.
    /// `phrase` is set when a plain "y" isn't enough and the user has to
    /// type it (and Enter); `typed` is what they've typed of it so far.
    Confirming { pending_line: String, report_summary: Vec<String>, phrase: Option<String>, typed: String },
    /// The shell's line buffer holds something this app cannot see (it was
    /// edited on the shell side — history recall, completion, Ctrl+R, …),
    /// so there is nothing to analyze. Enter still has to be confirmed
    /// explicitly, because the bytes to be executed are unknown.
    ConfirmingUnknown,
    /// A paste is being held back: it would run commands as soon as it
    /// arrives (several lines, and the shell didn't turn on bracketed
    /// paste), or it hides characters that don't show on screen. `text` is
    /// what will be sent if the user says yes.
    ConfirmingPaste { text: String, report_summary: Vec<String> },
}

impl PromptState {
    /// Whether a question is on screen (keys answer it instead of reaching
    /// the shell).
    pub fn is_prompting(&self) -> bool {
        !matches!(self, PromptState::Normal)
    }
}

/// A tab that isn't on screen: its panes keep running (and are pumped)
/// while the user looks at another tab.
pub struct TabSlot {
    pub tab: Tab,
    pub layout: LayoutState,
}

/// What happened with the mouse, already mapped onto one pane's cells by
/// the front end. `row` is signed because a drag can leave the pane (above
/// it is negative), which scrolls while selecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseInput {
    pub pane: u64,
    pub col: usize,
    pub row: isize,
    pub kind: MouseKind,
    pub mods: Modifiers,
    /// 1 for a single click, 2 for a double click, 3 for a triple click.
    pub clicks: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press(MouseButton),
    Release(MouseButton),
    Drag(MouseButton),
    Move,
    WheelUp,
    WheelDown,
}

/// How new shells start and how the app behaves; from the settings.
#[derive(Debug, Clone)]
pub struct Options {
    /// `None` uses `$SHELL`.
    pub shell: Option<String>,
    /// Add the shell's marks (`ut-shell`), keeping its setup files here.
    pub shell_setup: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Where the first shell starts; later ones start where you are.
    pub folder: Option<String>,
    pub scrollback: usize,
    /// Ask before a command at least this risky; `None` never asks.
    pub threshold: Option<Risk>,
    /// Make the most destructive commands need a typed "yes".
    pub type_to_confirm: bool,
    /// Where confirmed dangerous commands are noted down.
    pub audit_log: Option<PathBuf>,
}


impl Options {
    /// What the settings file says about shells and the safety check.
    pub fn from_profile(p: &ut_config::Profile) -> Options {
        let filled = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        Options {
            shell: filled(&p.shell).filter(|p| std::path::Path::new(p).exists()),
            shell_setup: p.shell_marks.unwrap_or(true).then(ut_shell::default_dir),
            env: p.environment.clone().into_iter().collect(),
            folder: filled(&p.starting_directory).map(|f| if f == "~" { home.clone() } else { f.strip_prefix("~/").map(|r| format!("{home}/{r}")).unwrap_or(f) }),
            scrollback: p.scrollback_lines.unwrap_or(10_000).min(1_000_000) as usize,
            // Anything unknown gets the usual level, never a laxer one.
            threshold: match p.warning_sensitivity.as_deref() {
                Some("never") => None,
                Some("low") => Some(Risk::Low),
                Some("high") => Some(Risk::High),
                Some("critical") => Some(Risk::Critical),
                _ => Some(Risk::Medium),
            },
            type_to_confirm: p.type_to_confirm.unwrap_or(true),
            audit_log: None,
        }
    }
}
impl Default for Options {
    fn default() -> Self {
        Options {
            shell: None,
            shell_setup: None,
            env: Vec::new(),
            folder: None,
            scrollback: 10_000,
            threshold: Some(Risk::Medium),
            type_to_confirm: false,
            audit_log: None,
        }
    }
}

/// Things that happened since the front end last asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    CommandFinished { pane: u64, tab: usize, block: Block },
    Bell { pane: u64 },
    WorkflowFinished { name: String, ok: bool },
    /// Something to tell the user in a line.
    Notice(String),
}

/// A pane whose program ended by itself, kept so its last words can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub code: Option<i32>,
}

/// How long the screen has to be quiet before the command line is read off
/// it, and the longest that is waited for.
const QUIET: Duration = Duration::from_millis(35);
const QUIET_LIMIT: Duration = Duration::from_millis(500);
/// A shell that ends sooner than this probably couldn't start.
const TOO_SOON: Duration = Duration::from_millis(1500);
/// How much output one pane may bring in per call, so a flood in one pane
/// doesn't freeze the window.
const PUMP_BUDGET: Duration = Duration::from_millis(5);

struct PaneState {
    since: Instant,
    last_output: Instant,
    bells: u64,
    /// Started for one program (ssh, a session), not a shell.
    program: Option<SpawnOptions>,
    /// Nothing typed here is kept in the history.
    private: bool,
    ended: Option<Ended>,
}

impl PaneState {
    fn new(program: Option<SpawnOptions>) -> Self {
        let now = Instant::now();
        PaneState { since: now, last_output: now, bells: 0, program, private: false, ended: None }
    }
}

/// An Enter that waits for the shell to finish drawing its line.
struct WaitingEnter {
    pane: u64,
    since: Instant,
    /// Keys pressed meanwhile, in order.
    keys: Vec<(Key, Modifiers)>,
}

/// Lines one wheel notch scrolls.
pub const WHEEL_LINES: usize = 3;

/// Everything `ut-tui` needs across one frame/event: the pane tree
/// (`ut-session::Tab`) plus the split layout over the same pane IDs
/// (`ut-ui::LayoutState`), plus per-pane best-effort input-line tracking.
pub struct App {
    /// The tab on screen. Other tabs wait in `parked`; switching swaps them.
    pub tab: Tab,
    pub layout: LayoutState,
    /// Every tab except the one on screen, in tab-bar order; the on-screen
    /// tab sits at position `active_tab` in that order.
    parked: Vec<TabSlot>,
    active_tab: usize,
    next_tab_id: u64,
    /// The split border being dragged with the mouse, if any.
    divider_drag: Option<Divider>,
    pending_lines: HashMap<u64, String>,
    /// Panes whose best-effort line tracker is out of sync with the
    /// shell's real line buffer (the user pressed a key that mutates the
    /// buffer in ways only the shell can see — history recall, Tab,
    /// Ctrl+R, …). Enter on such a pane must be confirmed explicitly
    /// ([`PromptState::ConfirmingUnknown`]) rather than analyzed against a
    /// stale guess, or shell-side edits become a safety-gate bypass.
    desynced_lines: HashSet<u64>,
    pub prompt: PromptState,
    privilege: PrivilegeContext,
    next_id: u64,
    pub should_quit: bool,
    /// Dynamically-loaded plugins (see `ut-plugin-loader`), driven from
    /// `handle_key`'s Enter path (`on_command`) and `pump_all` (`on_output`).
    plugins: Vec<LoadedPlugin>,
    /// Publisher keys this app instance trusts for loading plugins.
    plugin_keyring: Keyring,
    /// Human-readable log of plugin activity: load successes/failures and
    /// every `ShowMessage`/`SuggestCommand`/`RunCommand` a plugin returned.
    /// A front end surfaces this however it likes (status line, toast,
    /// side panel) — `App` itself has no UI opinion.
    pub plugin_messages: Vec<String>,
    pub options: Options,
    states: HashMap<u64, PaneState>,
    events: Vec<Event>,
    waiting_enter: Option<WaitingEnter>,
    /// The command history, once the front end has opened it.
    pub history: Option<Store>,
    /// Keep nothing from now on (new panes are private too).
    pub private: bool,
    /// Typing goes to every pane of the tab.
    pub broadcast: bool,
    pub find: Option<Find>,
    pub runner: Option<Runner>,
    /// Folders of tabs closed lately, to open them again.
    closed: VecDeque<TabSnapshot>,
    /// Commands to run in shells that are still starting.
    startup: Vec<(u64, String)>,
}

impl App {
    /// Open with the user's settings.
    pub fn with_options(cols: u16, rows: u16, options: Options) -> std::io::Result<Self> {
        let folder = options.folder.clone();
        let pane = spawn_shell(1, cols, rows, folder, &options)?;
        let mut app = Self::around(pane)?;
        app.options = options;
        Ok(app)
    }

    /// Open with the login shell and nothing added.
    pub fn new(cols: u16, rows: u16) -> std::io::Result<Self> {
        Self::around(Pane::spawn(1, cols, rows, None, PrivilegeContext::local_normal_user())?)
    }

    fn around(pane: Pane) -> std::io::Result<Self> {
        let privilege = PrivilegeContext::local_normal_user();
        // Non-blocking from birth: the event loop polls panes on every
        // tick, so a blocking fd would stall it on the first idle read
        // (the deadlock GOTCHAS.md documents).
        pane.set_nonblocking(true)?;
        let mut tab = Tab::new(1, "main");
        tab.add_pane(pane);
        Ok(App {
            tab,
            layout: LayoutState::new(Layout::leaf(1)),
            parked: Vec::new(),
            active_tab: 0,
            next_tab_id: 2,
            divider_drag: None,
            pending_lines: HashMap::new(),
            desynced_lines: HashSet::new(),
            prompt: PromptState::Normal,
            privilege,
            next_id: 2,
            should_quit: false,
            plugins: Vec::new(),
            plugin_keyring: Keyring::new(),
            plugin_messages: Vec::new(),
            options: Options::default(),
            states: HashMap::from([(1, PaneState::new(None))]),
            events: Vec::new(),
            waiting_enter: None,
            history: None,
            private: false,
            broadcast: false,
            find: None,
            runner: None,
            closed: VecDeque::new(),
            startup: Vec::new(),
        })
    }

    #[cfg(test)]
    /// Test-only constructor mirroring `new` but running a deterministic
    /// command instead of the login shell — `/bin/cat` echoes exactly what
    /// it receives, so tests can assert on written bytes without caring
    /// what shell/prompt this machine has.
    pub(crate) fn new_with_command(
        program: &str,
        args: &[&str],
        cols: u16,
        rows: u16,
    ) -> std::io::Result<Self> {
        let privilege = PrivilegeContext::local_normal_user();
        Self::around(Pane::spawn_command(1, program, args, cols, rows, None, privilege)?)
    }

    /// Trust a publisher's signing key for dynamically-loaded plugins.
    /// Must be called before [`App::load_plugins_from_dir`] for that
    /// publisher's plugins to pass verification — see
    /// `ut-plugin-signing::Keyring::trust`.
    pub fn trust_plugin_publisher(&mut self, public_key_hex: &str, label: &str) {
        let _ = self.plugin_keyring.trust(public_key_hex, label);
    }

    /// Scan `dir` for `<name>.so` files with a sibling `<name>.manifest.json`
    /// holding a JSON-encoded `ut_plugin_signing::SignedManifest`, and load
    /// the ones that verify against this app's trusted keyring via
    /// `ut_plugin_loader::load_verified`. A plugin that's missing its
    /// manifest, fails to parse, or fails verification is skipped — not
    /// fatal to the rest of the scan — with the reason recorded in
    /// [`App::plugin_messages`]. Returns how many plugins actually loaded.
    ///
    /// # Safety
    /// This loads and executes native code from every verified `.so` in
    /// `dir`. Only point it at a directory the user actually intends to
    /// load plugins from — verification proves a plugin is untampered and
    /// from a trusted publisher, not that the publisher's code is safe to
    /// run unsupervised (see `ut-plugin-loader`'s module docs).
    pub unsafe fn load_plugins_from_dir(&mut self, dir: &Path) -> usize {
        let mut loaded = 0;
        let Ok(entries) = std::fs::read_dir(dir) else {
            self.plugin_messages.push(format!("plugin directory unreadable: {}", dir.display()));
            return 0;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("so") {
                continue;
            }
            match load_one_plugin(&path, &self.plugin_keyring) {
                Ok(plugin) => {
                    self.plugin_messages.push(format!("loaded plugin: {}", plugin.id()));
                    self.plugins.push(plugin);
                    loaded += 1;
                }
                Err(reason) => self.plugin_messages.push(format!("plugin not loaded ({}): {reason}", path.display())),
            }
        }
        loaded
    }

    /// Notify every loaded plugin that `command` is about to run (after
    /// this app's own safety gate already decided to forward it) and
    /// record whatever `PluginAction` each one returns. A plugin can never
    /// cause a command to run by returning `RunCommand` here — dynamic
    /// plugins have no write-access permission grant in this version, so
    /// it's surfaced as a message, never executed, matching "never execute
    /// silently" for in-process plugins too.
    fn notify_plugins_of_command(&mut self, command: &str) {
        for plugin in &mut self.plugins {
            if plugin.may("read_commands") {
                let action = plugin.on_command(command);
                record_plugin_action(&mut self.plugin_messages, &action);
            }
        }
    }

    pub fn active_pane_id(&self) -> Option<u64> {
        self.tab.active_pane().map(|p| p.id)
    }

    /// Pump all panes' output into their `Terminal`s. Call this on every
    /// tick/idle loop iteration; individual `Pane`s must already be in
    /// non-blocking mode (see `ut_session::Pane::set_nonblocking`) or this
    /// will stall on whichever pane has no output ready.
    pub fn pump_all(&mut self) {
        // Typing into every pane ends with the second-last one, so a later
        // split doesn't surprise anyone.
        self.broadcast &= self.tab.panes().len() > 1;
        let mut buf = [0u8; 16384];
        let has_plugins = !self.plugins.is_empty();
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let mut finished: Vec<(usize, u64, Block)> = Vec::new();
        let mut ended: Vec<(u64, Option<i32>)> = Vec::new();
        let active_tab = self.active_tab;
        let parked = self.parked.iter_mut().enumerate().flat_map(|(i, slot)| {
            let tab = if i < active_tab { i } else { i + 1 };
            slot.tab.panes_mut().iter_mut().map(move |p| (tab, p))
        });
        for (tab, pane) in self.tab.panes_mut().iter_mut().map(|p| (active_tab, p)).chain(parked) {
            let state = self.states.entry(pane.id).or_insert_with(|| PaneState::new(None));
            if state.ended.is_some() {
                continue;
            }
            let start = Instant::now();
            loop {
                match pane.pump_output_captured(&mut buf) {
                    Ok(Some([])) => {
                        let code = match pane.try_wait() {
                            Ok(ut_pty::PtyExitStatus::Exited(c)) => Some(c),
                            Ok(ut_pty::PtyExitStatus::Signaled(s)) => Some(128 + s),
                            _ => None,
                        };
                        ended.push((pane.id, code));
                        break;
                    }
                    Ok(Some(data)) => {
                        state.last_output = Instant::now();
                        if has_plugins {
                            chunks.push(data.to_vec());
                        }
                        if start.elapsed() > PUMP_BUDGET {
                            break;
                        }
                    }
                    Ok(None) => {
                        // Something left in the background can keep the
                        // terminal open after its shell has gone.
                        match pane.try_wait() {
                            Ok(ut_pty::PtyExitStatus::Exited(c)) => ended.push((pane.id, Some(c))),
                            Ok(ut_pty::PtyExitStatus::Signaled(s)) => ended.push((pane.id, Some(128 + s))),
                            _ => {}
                        }
                        break;
                    }
                    Err(_) => {
                        ended.push((pane.id, None));
                        break;
                    }
                }
            }
            if pane.terminal.bell_count != state.bells {
                state.bells = pane.terminal.bell_count;
                self.events.push(Event::Bell { pane: pane.id });
            }
            finished.extend(pane.terminal.blocks.take_finished().into_iter().map(|b| (tab, pane.id, b)));
        }
        for chunk in &chunks {
            let text = String::from_utf8_lossy(chunk);
            for plugin in &mut self.plugins {
                if plugin.may("read_output") {
                    let action = plugin.on_output(&text);
                    record_plugin_action(&mut self.plugin_messages, &action);
                }
            }
        }
        for (tab, pane, block) in finished {
            self.command_finished(tab, pane, block);
        }
        for (pane, code) in ended {
            self.pane_ended(pane, code);
        }
        self.settle_waiting_enter();
        self.run_startup_commands();
        self.advance_workflow();
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn command_finished(&mut self, tab: usize, pane: u64, block: Block) {
        self.remember(pane, &block.command, block.directory.as_deref(), block.exit, block.started_ms);
        if let Some(runner) = self.runner.as_mut().filter(|r| r.pane == pane) {
            runner.command_ended(block.exit.unwrap_or(0));
        }
        self.events.push(Event::CommandFinished { pane, tab, block });
    }

    /// Put a command in the history. A leading space, a private pane or
    /// private mode keep it out.
    fn remember(&mut self, pane: u64, command: &str, folder: Option<&str>, exit: Option<i32>, started_ms: Option<u64>) {
        if command.trim().is_empty() || command.starts_with(' ') || self.is_private(pane) {
            return;
        }
        let folder = folder.and_then(ut_links::folder_from_osc7).unwrap_or_default();
        let mut entry = HistoryEntry::now(command.trim(), folder, "default");
        entry.exit_status = exit;
        if let Some(ms) = started_ms {
            entry.timestamp = ms / 1000;
        }
        if let Some(Err(e)) = self.history.as_mut().map(|h| h.add(entry)) {
            self.events.push(Event::Notice(format!("The history could not be saved: {e}")));
            self.history = None;
        }
    }

    pub fn is_private(&self, pane: u64) -> bool {
        self.private || self.states.get(&pane).is_some_and(|s| s.private)
    }

    /// Stop keeping what's typed in the active pane (or start again).
    pub fn toggle_private_pane(&mut self) {
        if let Some(state) = self.active_pane_id().and_then(|id| self.states.get_mut(&id)) {
            state.private = !state.private;
        }
    }

    /// A pane's program ended. A shell the user left closes its pane; one
    /// that failed to start, or a program like ssh, stays so the reason can
    /// be read.
    fn pane_ended(&mut self, id: u64, code: Option<i32>) {
        let Some(state) = self.states.get_mut(&id) else { return };
        let failed = code != Some(0);
        let keep = (state.program.is_some() && failed) || (failed && state.since.elapsed() < TOO_SOON);
        if keep {
            state.ended = Some(Ended { code });
        } else {
            self.close_pane(id);
        }
    }

    /// Set once the pane's program has ended and the pane was kept.
    pub fn ended(&self, id: u64) -> Option<&Ended> {
        self.states.get(&id).and_then(|s| s.ended.as_ref())
    }

    /// Start an ended pane's program again in the same place.
    pub fn restart_pane(&mut self, id: u64) {
        let Some(state) = self.states.get(&id).filter(|s| s.ended.is_some()) else { return };
        let program = state.program.clone();
        let Some(old) = self.tab.panes().iter().find(|p| p.id == id) else { return };
        let (cols, rows) = (old.terminal.cols() as u16, old.terminal.rows() as u16);
        let pane = match &program {
            Some(o) => spawn_program(id, cols, rows, o, &self.options),
            None => spawn_shell(id, cols, rows, None, &self.options),
        };
        match pane {
            Ok(pane) => {
                if let Some(slot) = self.tab.panes_mut().iter_mut().find(|p| p.id == id) {
                    *slot = pane;
                }
                self.states.insert(id, PaneState::new(program));
                self.pending_lines.remove(&id);
                self.desynced_lines.remove(&id);
            }
            Err(e) => self.events.push(Event::Notice(format!("It could not be started again: {e}"))),
        }
    }

    /// The folder a pane is in, as its shell or the system reports it.
    pub fn folder_of(&self, id: u64) -> Option<String> {
        let pane = self.any_pane(id)?;
        let context = process::context(pane.foreground_pid());
        if !context.is_remote {
            if let Some(folder) = process::folder(pane.shell_pid()) {
                return Some(folder);
            }
        }
        pane.terminal.reported_cwd.as_deref().and_then(ut_links::folder_from_osc7)
    }

    pub fn active_folder(&self) -> Option<String> {
        self.active_pane_id().and_then(|id| self.folder_of(id))
    }

    /// Who and where commands typed in this pane run.
    pub fn context_of(&self, id: u64) -> PrivilegeContext {
        self.any_pane(id).map(|p| process::context(p.foreground_pid())).unwrap_or_default()
    }

    fn any_pane(&self, id: u64) -> Option<&Pane> {
        self.tab.panes().iter().chain(self.parked.iter().flat_map(|s| s.tab.panes())).find(|p| p.id == id)
    }

    /// What command block `block` in a pane printed.
    pub fn output_of(&self, pane: u64, block: u32) -> Option<String> {
        let terminal = &self.any_pane(pane)?.terminal;
        terminal.block_output(block).map(|(from, to)| terminal.text_between(from, to))
    }

    /// The program running in a pane, when it isn't just the shell waiting.
    pub fn running_in(&self, id: u64) -> Option<String> {
        let pane = self.any_pane(id)?;
        let front = pane.foreground_pid()?;
        if self.states.get(&id).is_some_and(|s| s.ended.is_some()) || (front == pane.shell_pid() && self.states.get(&id).is_some_and(|s| s.program.is_none())) {
            return None;
        }
        process::name(front)
    }

    /// Programs that would be ended by closing tab `index`.
    pub fn running_in_tab(&self, index: usize) -> Vec<String> {
        let ids: Vec<u64> = self.tab_at(index).map(|t| t.panes().iter().map(|p| p.id).collect()).unwrap_or_default();
        ids.into_iter().filter_map(|id| self.running_in(id)).collect()
    }

    fn tab_at(&self, index: usize) -> Option<&Tab> {
        match index.cmp(&self.active_tab) {
            std::cmp::Ordering::Equal => Some(&self.tab),
            std::cmp::Ordering::Less => self.parked.get(index).map(|s| &s.tab),
            std::cmp::Ordering::Greater => self.parked.get(index - 1).map(|s| &s.tab),
        }
    }

    fn tab_at_mut(&mut self, index: usize) -> Option<&mut Tab> {
        match index.cmp(&self.active_tab) {
            std::cmp::Ordering::Equal => Some(&mut self.tab),
            std::cmp::Ordering::Less => self.parked.get_mut(index).map(|s| &mut s.tab),
            std::cmp::Ordering::Greater => self.parked.get_mut(index - 1).map(|s| &mut s.tab),
        }
    }

    /// Apply changed settings to the shells that are already open.
    pub fn apply_options(&mut self, options: Options) {
        let parked = self.parked.iter_mut().flat_map(|s| s.tab.panes_mut().iter_mut());
        for pane in self.tab.panes_mut().iter_mut().chain(parked) {
            pane.confirmation_threshold = options.threshold;
            pane.terminal.set_scrollback_limit(options.scrollback);
        }
        self.options = options;
    }

    /// The descriptors of all live panes, for waiting for output.
    pub fn output_fds(&self) -> Vec<i32> {
        let panes = self.tab.panes().iter().chain(self.parked.iter().flat_map(|s| s.tab.panes()));
        panes.filter(|p| self.ended(p.id).is_none()).map(Pane::output_fd).collect()
    }

    /// Is something about to happen without new output or input: an Enter
    /// waiting for a quiet screen, commands for shells that are starting?
    pub fn is_waiting(&self) -> bool {
        self.waiting_enter.is_some() || !self.startup.is_empty()
    }

    /// End every shell, when the app closes.
    pub fn hang_up_all(&self) {
        self.tab.panes().iter().chain(self.parked.iter().flat_map(|s| s.tab.panes())).for_each(Pane::hangup);
    }

    /// Every pane in every tab.
    pub fn for_each_terminal(&mut self, mut f: impl FnMut(&mut GridTerminal)) {
        let parked = self.parked.iter_mut().flat_map(|s| s.tab.panes_mut().iter_mut());
        self.tab.panes_mut().iter_mut().chain(parked).for_each(|p| f(&mut p.terminal));
    }

    /// Split the active pane. `cols`/`rows` is only the new shell's first
    /// size; front ends then fit every pane to its real space.
    pub fn split_active(&mut self, direction: SplitDirection, cols: u16, rows: u16) -> std::io::Result<()> {
        let Some(active_id) = self.active_pane_id() else { return Ok(()) };
        if self.layout.zoomed.is_some() {
            self.layout.unzoom();
        }
        let new_id = self.next_id;
        self.next_id += 1;
        let folder = self.active_folder();
        // Non-blocking from birth (see `spawn_shell`): panes are polled by
        // one loop, and a blocking read would stall all of them.
        let pane = spawn_shell(new_id, cols, rows, folder, &self.options)?;
        self.states.insert(new_id, PaneState::new(None));
        self.tab.add_pane(pane);
        self.tab.focus_pane(new_id);
        self.layout.layout.split(active_id, new_id, direction);
        Ok(())
    }

    pub fn close_active(&mut self) {
        if let Some(id) = self.active_pane_id() {
            self.close_pane(id);
        }
    }

    /// Close one pane, in whichever tab it is; its tab goes with the last.
    pub fn close_pane(&mut self, id: u64) {
        self.pending_lines.remove(&id);
        self.desynced_lines.remove(&id);
        self.states.remove(&id);
        if self.waiting_enter.as_ref().is_some_and(|w| w.pane == id) {
            self.waiting_enter = None;
        }
        if let Some(r) = self.runner.as_mut().filter(|r| r.pane == id) {
            r.stop();
        }
        if self.tab.panes().iter().any(|p| p.id == id) {
            if self.tab.panes().len() == 1 {
                self.close_tab();
                return;
            }
            if self.active_pane_id() == Some(id) {
                self.prompt = PromptState::Normal;
            }
            close_in(&mut self.tab, &mut self.layout, id);
            return;
        }
        if let Some(i) = self.parked.iter().position(|s| s.tab.panes().iter().any(|p| p.id == id)) {
            let slot = &mut self.parked[i];
            if slot.tab.panes().len() > 1 {
                close_in(&mut slot.tab, &mut slot.layout, id);
            } else {
                let slot = self.parked.remove(i);
                slot.tab.panes().iter().for_each(Pane::hangup);
                if i < self.active_tab {
                    self.active_tab -= 1;
                }
            }
        }
    }

    // ---- Panes ------------------------------------------------------------

    pub fn focus_side(&mut self, side: Side) {
        if let Some(next) = self.active_pane_id().and_then(|id| self.layout.layout.neighbour(id, side)) {
            self.layout.unzoom();
            self.tab.focus_pane(next);
        }
    }

    /// Trade places with the pane on that side, keeping the focus.
    pub fn move_pane(&mut self, side: Side) {
        if let Some(id) = self.active_pane_id() {
            if let Some(other) = self.layout.layout.neighbour(id, side) {
                self.layout.layout.swap(id, other);
            }
        }
    }

    /// Push the border on that side outward; if that side is the edge of
    /// the window, pull the opposite border inward instead.
    pub fn resize_pane(&mut self, side: Side) {
        let Some(id) = self.active_pane_id() else { return };
        let opposite = match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Up => Side::Down,
            Side::Down => Side::Up,
        };
        if !self.layout.layout.grow(id, side, 0.04) {
            self.layout.layout.grow(id, opposite, -0.04);
        }
    }

    pub fn arrange(&mut self, preset: Preset) {
        if let Some(layout) = Layout::preset(preset, &self.layout.layout.leaves()) {
            self.layout = LayoutState::new(layout);
        }
    }

    pub fn zoom_active(&mut self) {
        if let Some(id) = self.active_pane_id() {
            if self.layout.zoomed == Some(id) {
                self.layout.unzoom();
            } else {
                self.layout.zoom(id);
            }
        }
    }

    /// Handle one key press for the active pane. This is the pure,
    /// testable core of the event loop — `main.rs` only translates
    /// `crossterm::event::KeyEvent` into `(Key, Modifiers)` and calls this.
    ///
    /// # The Enter gate and how it stays honest
    ///
    /// Every character the user types is forwarded to the shell as it is
    /// typed (the shell owns its line editor); in parallel, [`App`]
    /// accumulates a best-effort copy of the line. On Enter (or its
    /// byte-identical aliases Ctrl+M/Ctrl+J — forwarding those raw would
    /// execute the line with no analysis at all, which was a real bypass),
    /// that copy is run through `ut-safety` and, if risky enough, held
    /// back for confirmation. Two invariants keep this from becoming
    /// theater:
    ///
    /// 1. *Cancel really cancels.* The typed characters are already in the
    ///    shell's buffer, so "n" sends Ctrl+U (readline/ZLE kill-whole-
    ///    line) — otherwise the next bare Enter would run the "cancelled"
    ///    command. Same for confirming: only the Enter keystroke is sent,
    ///    never the text again (it's already there; re-sending executes
    ///    the command twice).
    /// 2. *Unknown lines are not guessed.* Keys that mutate the shell's
    ///    buffer invisibly (history recall, Tab completion, Ctrl+R, Ctrl+W,
    ///    Delete, Alt bindings) mark the pane desynced
    ///    ([`PromptState::ConfirmingUnknown`] on Enter) instead of
    ///    analyzing a stale copy. Pure cursor moves don't desync: they
    ///    don't change the buffer's content, only where the next typed
    ///    character lands.
    pub fn handle_key(&mut self, key: Key, mods: Modifiers) {
        if let Some(waiting) = self.waiting_enter.as_mut() {
            waiting.keys.push((key, mods));
            return;
        }
        if let Some(id) = self.active_pane_id().filter(|id| self.ended(*id).is_some()) {
            match key {
                Key::Enter => self.restart_pane(id),
                Key::Escape => self.close_pane(id),
                Key::Char('d') if mods.ctrl => self.close_pane(id),
                _ => {}
            }
            return;
        }
        if let PromptState::Confirming { pending_line, phrase, typed, .. } = self.prompt.clone() {
            if let (Some(phrase), false) = (&phrase, key == Key::Escape) {
                match key {
                    Key::Char(c) if !mods.ctrl && !mods.alt => self.type_phrase(|t| t.push(c)),
                    Key::Backspace => self.type_phrase(|t| {
                        t.pop();
                    }),
                    Key::Enter if typed.eq_ignore_ascii_case(phrase) => {
                        self.send_confirmed_line(&pending_line);
                        self.prompt = PromptState::Normal;
                    }
                    _ => {}
                }
                return;
            }
            match key {
                Key::Char('y') | Key::Char('Y') => {
                    self.send_confirmed_line(&pending_line);
                    self.prompt = PromptState::Normal;
                }
                Key::Char('n') | Key::Char('N') | Key::Escape => {
                    self.prompt = PromptState::Normal;
                    if let Some(id) = self.active_pane_id() {
                        self.cancel_pending_line(id);
                    }
                }
                _ => {} // ignore other input while a confirmation is pending
            }
            return;
        }
        if let PromptState::ConfirmingPaste { text, .. } = self.prompt.clone() {
            match key {
                Key::Char('y') | Key::Char('Y') => {
                    self.prompt = PromptState::Normal;
                    if let Some(id) = self.active_pane_id() {
                        self.send_paste(id, &text);
                    }
                }
                Key::Char('n') | Key::Char('N') | Key::Escape => self.prompt = PromptState::Normal,
                _ => {}
            }
            return;
        }
        if self.prompt == PromptState::ConfirmingUnknown {
            match key {
                Key::Char('y') | Key::Char('Y') => {
                    // The line's characters are already in the shell's
                    // editor (typed before it went unknown, or edited on
                    // the shell side) — the confirmation sends the Enter
                    // keystroke only, via the raw path this pane's other
                    // keystrokes use.
                    if let Some(id) = self.active_pane_id() {
                        if let Some(pane) = self.tab.panes_mut().iter_mut().find(|p| p.id == id) {
                            let _ = pane.write_raw(b"\r");
                        }
                        self.pending_lines.insert(id, String::new());
                        self.desynced_lines.remove(&id);
                    }
                    self.prompt = PromptState::Normal;
                }
                Key::Char('n') | Key::Char('N') | Key::Escape => {
                    self.prompt = PromptState::Normal;
                    if let Some(id) = self.active_pane_id() {
                        self.cancel_pending_line(id);
                    }
                }
                _ => {}
            }
            return;
        }

        for id in self.input_panes() {
            self.key_to_pane(id, key, mods);
        }
        if is_enter(key, mods) {
            self.submit_lines();
        }
    }

    /// The panes typing goes to: the active one, or all of the tab's.
    fn input_panes(&self) -> Vec<u64> {
        match self.active_pane_id() {
            Some(_) if self.broadcast => self.tab.panes().iter().map(|p| p.id).filter(|id| self.ended(*id).is_none()).collect(),
            Some(id) => vec![id],
            None => Vec::new(),
        }
    }

    fn type_phrase(&mut self, change: impl FnOnce(&mut String)) {
        if let PromptState::Confirming { typed, .. } = &mut self.prompt {
            change(typed);
        }
    }

    /// One key other than Enter for one pane: forward it and follow along
    /// in the local copy of the line.
    fn key_to_pane(&mut self, id: u64, key: Key, mods: Modifiers) {
        if is_enter(key, mods) {
            return;
        }
        match key {
            Key::Char(c) if mods.is_none() => {
                self.pending_lines.entry(id).or_default().push(c);
                self.forward_raw(id, key, mods);
            }
            Key::Backspace if !mods.ctrl && !mods.alt => {
                if let Some(line) = self.pending_lines.get_mut(&id) {
                    line.pop();
                }
                self.forward_raw(id, key, mods);
            }
            Key::Char('c' | 'u') if mods.ctrl => {
                self.pending_lines.insert(id, String::new());
                self.desynced_lines.remove(&id);
                self.forward_raw(id, key, mods);
            }
            _ => {
                if line_buffer_mutation(key, mods) {
                    self.pending_lines.remove(&id);
                    self.desynced_lines.insert(id);
                }
                self.forward_raw(id, key, mods);
            }
        }
    }

    /// The Enter gate, shared by Enter, Ctrl+M, and Ctrl+J (all three are
    /// accept-line to a readline-based shell). Uses each pane's own
    /// `confirmation_threshold` rather than a hardcoded level, so the
    /// sensitivity setting applies.
    ///
    /// What Enter would run comes from the local copy of the line while it
    /// can be trusted. After history recall or completion it can't, and the
    /// line is read off the screen instead, once the shell has stopped
    /// drawing (see `gate`). Only when that isn't possible either is the
    /// user asked about a line nobody can see.
    fn submit_lines(&mut self) {
        let Some(active) = self.active_pane_id() else { return };
        // A program reading a password shows nothing and runs nothing.
        if self.tab.active_pane().is_some_and(|p| p.input_hidden()) && !self.broadcast {
            self.accept(active, None);
            return;
        }
        let panes = self.input_panes();
        if panes.iter().any(|id| self.desynced_lines.contains(id) && self.asks_in(*id)) {
            let readable = panes.iter().filter(|id| self.desynced_lines.contains(id)).all(|id| self.can_read_screen(*id));
            if readable {
                self.waiting_enter = Some(WaitingEnter { pane: active, since: Instant::now(), keys: Vec::new() });
            } else {
                self.prompt = PromptState::ConfirmingUnknown;
            }
            return;
        }
        self.check_and_submit(&panes);
    }

    /// Is what's typed into this pane checked at all?
    fn asks_in(&self, id: u64) -> bool {
        self.tab.panes().iter().any(|p| p.id == id && p.confirmation_threshold.is_some() && !process::takes_words(p.foreground_pid()))
    }

    /// Is there a line on screen the Enter check could read?
    fn can_read_screen(&self, id: u64) -> bool {
        let Some(t) = self.grid_for(id) else { return false };
        t.blocks.state != ShellState::Unknown || t.is_alternate_screen() || !t.cursor_line_text().is_empty()
    }

    fn settle_waiting_enter(&mut self) {
        let Some(waiting) = &self.waiting_enter else { return };
        let quiet = self.input_panes().iter().all(|id| self.states.get(id).is_none_or(|s| s.last_output.elapsed() > QUIET));
        if waiting.since.elapsed() < QUIET || (!quiet && waiting.since.elapsed() < QUIET_LIMIT) {
            return;
        }
        let Some(waiting) = self.waiting_enter.take() else { return };
        if self.active_pane_id() != Some(waiting.pane) {
            return;
        }
        let panes = self.input_panes();
        self.check_and_submit(&panes);
        for (key, mods) in waiting.keys {
            self.handle_key(key, mods);
        }
    }

    /// What Enter would run in a pane, and whether to ask first.
    fn risk_in(&self, id: u64) -> (Option<String>, Option<(String, Report)>) {
        let Some(pane) = self.tab.panes().iter().find(|p| p.id == id) else { return (None, None) };
        let threshold = pane.confirmation_threshold.filter(|_| self.asks_in(id));
        let mut context = self.privilege.clone();
        let here = process::context(pane.foreground_pid());
        if here.is_remote || here.privilege != ut_safety::Privilege::Normal {
            context = here;
        }
        let risky = |text: &str| {
            let report = ut_safety::analyze(text, &context);
            report.reaches(threshold).then(|| (text.to_string(), report))
        };
        if !self.desynced_lines.contains(&id) {
            let line = self.pending_lines.get(&id).cloned().unwrap_or_default();
            let found = if line.trim().is_empty() { None } else { risky(&line) };
            return (Some(line), found);
        }
        match pane.terminal.command_line() {
            // The shell says where the line starts, but any program can
            // fake that mark, so the whole screen line is checked too.
            Some(line) => {
                let found = risky(&line).or_else(|| gate::suspicious_part(&pane.terminal.cursor_line_text(), &context, threshold));
                (Some(line), found)
            }
            None => (None, gate::suspicious_part(&pane.terminal.cursor_line_text(), &context, threshold)),
        }
    }

    fn check_and_submit(&mut self, panes: &[u64]) {
        let mut lines = Vec::new();
        for &id in panes {
            let (line, found) = self.risk_in(id);
            if let Some((text, report)) = found {
                let phrase = (self.options.type_to_confirm && report.requires_type_to_confirm()).then(|| "yes".to_string());
                self.prompt = PromptState::Confirming { pending_line: text, report_summary: summarize(&report), phrase, typed: String::new() };
                return;
            }
            lines.push((id, line));
        }
        for (id, line) in lines {
            self.accept(id, line);
        }
    }

    /// Send the Enter keystroke; the line's characters are in the shell
    /// already. `line` is what it runs, when that's known.
    fn accept(&mut self, id: u64, line: Option<String>) {
        self.forward_raw(id, Key::Enter, Modifiers::none());
        self.pending_lines.insert(id, String::new());
        self.desynced_lines.remove(&id);
        let Some(line) = line.filter(|l| !l.trim().is_empty()) else { return };
        self.notify_plugins_of_command(&line);
        // Shells with marks report commands themselves, with their result.
        if self.grid_for(id).is_some_and(|t| t.blocks.state == ShellState::Unknown && !t.is_alternate_screen()) {
            self.remember(id, &line, None, None, None);
        }
    }

    // ---- Commands from the app itself ---------------------------------------

    /// Type a command into the active shell. With `submit`, Enter follows,
    /// through the same check as if the user had typed it all. Refused
    /// while something else is running there.
    pub fn type_command(&mut self, command: &str, submit: bool) -> Result<(), String> {
        let id = self.active_pane_id().ok_or("no shell is open")?;
        self.type_command_in(id, command, submit)
    }

    fn type_command_in(&mut self, id: u64, command: &str, submit: bool) -> Result<(), String> {
        if self.prompt.is_prompting() || self.waiting_enter.is_some() {
            return Err("answer the question first".into());
        }
        if self.ended(id).is_some() {
            return Err("the program in this pane has ended".into());
        }
        let Some(pane) = self.tab.panes().iter().find(|p| p.id == id) else { return Err("the pane isn't in this tab".into()) };
        let marked = pane.terminal.blocks.state;
        let busy = marked == ShellState::Running || pane.terminal.is_alternate_screen() || pane.input_hidden() || (marked == ShellState::Unknown && self.running_in(id).is_some());
        if busy {
            return Err("another program is running in this pane".into());
        }
        let command = sanitize_paste(command.trim());
        if command.contains('\r') {
            return Err("it has more than one line".into());
        }
        // Whatever was half typed would become part of the command.
        self.key_to_pane(id, Key::Char('u'), Modifiers::ctrl());
        if let Some(pane) = self.tab.panes_mut().iter_mut().find(|p| p.id == id) {
            pane.terminal.scroll_view_to_bottom();
            let _ = pane.write_raw(command.as_bytes());
        }
        self.pending_lines.insert(id, command);
        self.tab.focus_pane(id);
        if submit {
            self.check_and_submit(&[id]);
        }
        Ok(())
    }

    /// Run a workflow in the active pane.
    pub fn start_workflow(&mut self, workflow: ut_plugin_workflow::Workflow) -> Result<(), String> {
        let id = self.active_pane_id().ok_or("no shell is open")?;
        if self.runner.as_ref().is_some_and(|r| !r.is_finished()) {
            return Err("another workflow is still running".into());
        }
        if workflow.steps.is_empty() {
            return Err("it has no steps yet".into());
        }
        if self.grid_for(id).is_some_and(|t| t.blocks.state != ShellState::Prompt) {
            return Err("the shell here has to be waiting for a command, and be Bash, Zsh or Fish".into());
        }
        self.runner = Some(Runner::new(workflow, id));
        Ok(())
    }

    fn advance_workflow(&mut self) {
        let Some(runner) = self.runner.as_mut() else { return };
        // The user is being asked about a step, or looks at another tab.
        if self.prompt.is_prompting() || !self.tab.panes().iter().any(|p| p.id == runner.pane) {
            return;
        }
        let pane = runner.pane;
        let name = runner.workflow.name.clone();
        // The next prompt has to be drawn before more is typed.
        let at_prompt = self.tab.panes().iter().any(|p| p.id == pane && p.terminal.blocks.state == ShellState::Prompt && p.terminal.command_line().is_some());
        if runner.is_finished() {
            let ok = runner.succeeded();
            if !std::mem::replace(&mut runner.reported, true) {
                self.events.push(Event::WorkflowFinished { name, ok });
            }
            return;
        }
        if !runner.is_running() && !at_prompt {
            return;
        }
        match runner.poll(Instant::now()) {
            Next::Submit(command) => {
                if let Err(why) = self.type_command_in(pane, &command, true) {
                    if let Some(r) = self.runner.as_mut() {
                        r.stop();
                    }
                    self.events.push(Event::Notice(format!("\"{name}\" stopped: {why}")));
                }
            }
            Next::Interrupt => self.key_to_pane(pane, Key::Char('c'), Modifiers::ctrl()),
            Next::Wait | Next::Finished { .. } => {}
        }
    }

    fn run_startup_commands(&mut self) {
        if self.startup.is_empty() || self.prompt.is_prompting() {
            return;
        }
        let ready = self.startup.iter().position(|(id, _)| self.tab.panes().iter().any(|p| p.id == *id && p.terminal.command_line().is_some()));
        if let Some(i) = ready {
            let (id, command) = self.startup.remove(i);
            let _ = self.type_command_in(id, &command, true);
        }
    }

    /// A cancelled pending line was already forwarded to the shell char by
    /// char, so the shell's line editor still holds it. Send Ctrl+U
    /// (readline/ZLE kill-whole-line) to erase it there too — otherwise
    /// the "cancelled" command runs on the next bare Enter.
    fn cancel_pending_line(&mut self, id: u64) {
        for id in if self.broadcast { self.input_panes() } else { vec![id] } {
            self.forward_raw(id, Key::Char('u'), Modifiers::ctrl());
            self.pending_lines.insert(id, String::new());
            self.desynced_lines.remove(&id);
        }
        // Saying no to a workflow's step stops the workflow.
        if let Some(r) = self.runner.as_mut().filter(|r| r.pane == id) {
            r.stop();
        }
    }

    /// Send a line the user explicitly confirmed. The characters are
    /// already in the shell's editor (they were forwarded raw as typed), so
    /// only the Enter keystroke goes out — re-sending the text would make
    /// the shell execute the command twice (concatenated, as one line).
    fn send_confirmed_line(&mut self, line: &str) {
        self.note_confirmed(line);
        for id in self.input_panes() {
            self.accept(id, Some(line.to_string()));
        }
    }

    /// Keep a list of the risky commands the user said yes to.
    fn note_confirmed(&self, line: &str) {
        let Some(path) = &self.options.audit_log else { return };
        if self.active_pane_id().is_some_and(|id| self.is_private(id)) {
            return;
        }
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let when = ut_grid::blocks::now_ms() / 1000;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path) {
            let _ = writeln!(f, "{when}\t{}\t{}", self.active_folder().unwrap_or_default(), ut_secrets::redact(line).replace('\n', " "));
        }
    }

    fn forward_raw(&mut self, id: u64, key: Key, mods: Modifiers) {
        if let Some(pane) = self.tab.panes_mut().iter_mut().find(|p| p.id == id) {
            // Typing jumps back to the live screen, like every terminal.
            pane.terminal.scroll_view_to_bottom();
            let modes = EncodeModes {
                application_cursor_keys: pane.terminal.application_cursor_keys,
                application_keypad: pane.terminal.application_keypad,
            };
            let bytes = encode(key, mods, modes);
            let _ = pane.write_raw(&bytes);
        }
    }

    pub fn grid_for(&self, pane_id: u64) -> Option<&GridTerminal> {
        self.tab.panes().iter().find(|p| p.id == pane_id).map(|p| &p.terminal)
    }

    pub fn grid_for_mut(&mut self, pane_id: u64) -> Option<&mut GridTerminal> {
        self.tab.panes_mut().iter_mut().find(|p| p.id == pane_id).map(|p| &mut p.terminal)
    }

    // ---- Scrollback -------------------------------------------------------

    /// Scroll the active pane's view: positive goes back into history.
    pub fn scroll_active(&mut self, lines: isize) {
        if let Some(pane) = self.tab.active_pane_mut() {
            pane.terminal.scroll_view(lines);
        }
    }

    /// Half the active pane's height, the step for Shift+PageUp/PageDown.
    pub fn half_page(&self) -> isize {
        self.tab.active_pane().map(|p| (p.terminal.rows() / 2).max(1) as isize).unwrap_or(10)
    }

    // ---- Paste --------------------------------------------------------------

    /// Paste `text` into the active pane, through the safe-paste check.
    ///
    /// Control characters (ESC included) are stripped first, so a paste can
    /// never close bracketed-paste mode early or carry an escape sequence.
    /// The paste is held for a yes/no when it hides characters that don't
    /// show on screen, or when it has several lines and either the shell
    /// didn't turn on bracketed paste (each line would run the moment it
    /// arrives, skipping the Enter check) or the check finds the commands
    /// risky. A one-line paste goes straight in and is checked like typed
    /// text when Enter is pressed.
    pub fn paste(&mut self, text: &str) {
        if self.prompt.is_prompting() {
            return;
        }
        let Some(id) = self.active_pane_id() else { return };
        let clean = sanitize_paste(text);
        if clean.is_empty() {
            return;
        }
        let Some(pane) = self.tab.panes().iter().find(|p| p.id == id) else { return };
        let bracketed = pane.terminal.bracketed_paste;
        let threshold = pane.confirmation_threshold;
        let report = ut_safety::analyze_paste(&text.replace("\r\n", "\n"), &self.privilege);
        let hidden = report.paste_findings.iter().any(|f| f.category == "hidden-unicode" || f.category == "control-characters");
        let multi_line = clean.contains('\r');
        let risky = report.reaches(threshold.filter(|_| self.asks_in(id)));
        if threshold.is_some() && (hidden || (multi_line && (!bracketed || risky))) {
            let mut summary: Vec<String> = Vec::new();
            if multi_line && !bracketed {
                summary.push(format!("{} lines; each one runs as soon as it's pasted.", clean.matches('\r').count() + usize::from(!clean.ends_with('\r'))));
            }
            summary.extend(report.paste_findings.iter().map(|f| format!("[{}] {}", f.risk, f.explanation)));
            summary.extend(report.command_findings.iter().map(|f| format!("[{}] {}", f.risk, f.explanation)));
            summary.truncate(4);
            self.prompt = PromptState::ConfirmingPaste { text: clean, report_summary: summary };
        } else {
            self.send_paste(id, &clean);
        }
    }

    /// Write an already-checked paste. Raw write on purpose: the text goes
    /// into the shell's line editor exactly like typed characters (which
    /// also use the raw path), and the Enter gate still sees it — a
    /// one-line paste is added to the tracked line, while anything with a
    /// line break marks the line unknown so Enter asks first.
    fn send_paste(&mut self, id: u64, text: &str) {
        let Some(pane) = self.tab.panes_mut().iter_mut().find(|p| p.id == id) else { return };
        pane.terminal.scroll_view_to_bottom();
        let bytes = bracket_paste(text, pane.terminal.bracketed_paste);
        let _ = pane.write_raw(&bytes);
        if text.contains('\r') {
            self.pending_lines.remove(&id);
            self.desynced_lines.insert(id);
        } else if !self.desynced_lines.contains(&id) {
            self.pending_lines.entry(id).or_default().push_str(text);
        }
    }

    // ---- Selection, clipboard -----------------------------------------------

    /// The active pane's selected text, if anything is selected.
    pub fn selection_text(&self) -> Option<String> {
        self.tab.active_pane().and_then(|p| p.terminal.selection_text()).filter(|t| !t.is_empty())
    }

    pub fn clear_selection(&mut self) {
        if let Some(pane) = self.tab.active_pane_mut() {
            pane.terminal.clear_selection();
        }
    }

    /// Clipboard writes programs asked for with OSC 52, from every pane in
    /// every tab. Always drain this, even when they aren't allowed, so the
    /// requests don't pile up; whether to honour them is the front end's
    /// (and the user's setting's) call.
    pub fn take_clipboard_writes(&mut self) -> Vec<String> {
        let parked = self.parked.iter_mut().flat_map(|slot| slot.tab.panes_mut().iter_mut());
        self.tab.panes_mut().iter_mut().chain(parked).flat_map(|p| p.terminal.take_clipboard_requests()).collect()
    }

    // ---- Mouse ----------------------------------------------------------------

    /// Handle a mouse event on a pane. A press focuses the pane. If the
    /// program in it asked for the mouse (vim, htop, tmux), the event is
    /// reported to it — unless Shift is held, which always selects text
    /// instead, like other terminals. Otherwise: drag selects (double click
    /// a word, triple click a line) and the wheel scrolls history, or sends
    /// arrow keys on the alternate screen (`less`, `man`). Returns the
    /// selected text when a selection is finished, for front ends that copy
    /// on select.
    pub fn handle_mouse(&mut self, ev: MouseInput) -> Option<String> {
        if self.prompt.is_prompting() {
            return None;
        }
        if matches!(ev.kind, MouseKind::Press(_)) && self.active_pane_id() != Some(ev.pane) {
            self.tab.focus_pane(ev.pane);
        }
        let pane = self.tab.panes_mut().iter_mut().find(|p| p.id == ev.pane)?;
        let t = &mut pane.terminal;
        let rows = t.rows().max(1);
        let row = ev.row.clamp(0, rows as isize - 1) as usize;
        let col = ev.col.min(t.cols().saturating_sub(1));

        if t.mouse_reporting != MouseMode::Off && !ev.mods.shift {
            if let Some(bytes) = mouse_report(t.mouse_reporting, t.mouse_sgr, &ev, col, row) {
                let _ = pane.write_raw(&bytes);
            }
            return None;
        }

        match ev.kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let up = ev.kind == MouseKind::WheelUp;
                if t.is_alternate_screen() {
                    // Full-screen pagers have no scrollback here; arrow keys
                    // scroll them. Raw write without touching the line
                    // tracker: on the alternate screen the shell's line
                    // editor isn't the one reading these keys.
                    let modes = EncodeModes { application_cursor_keys: t.application_cursor_keys, application_keypad: t.application_keypad };
                    let key = if up { Key::Up } else { Key::Down };
                    let bytes = encode(key, Modifiers::none(), modes).repeat(WHEEL_LINES);
                    let _ = pane.write_raw(&bytes);
                } else {
                    t.scroll_view(if up { WHEEL_LINES as isize } else { -(WHEEL_LINES as isize) });
                }
                None
            }
            MouseKind::Press(MouseButton::Left) => {
                let kind = match ev.clicks {
                    0 | 1 => SelectionKind::Simple,
                    2 => SelectionKind::Word,
                    _ => SelectionKind::Line,
                };
                t.start_selection(row, col, kind);
                None
            }
            MouseKind::Drag(MouseButton::Left) => {
                if ev.row < 0 {
                    t.scroll_view(1);
                } else if ev.row >= rows as isize {
                    t.scroll_view(-1);
                }
                t.extend_selection(row, col);
                None
            }
            MouseKind::Release(MouseButton::Left) => {
                let sel = t.selection()?;
                if sel.kind == SelectionKind::Simple && sel.anchor == sel.head {
                    // A plain click: nothing selected.
                    t.clear_selection();
                    return None;
                }
                t.selection_text().filter(|s| !s.is_empty())
            }
            _ => None,
        }
    }

    /// Start dragging the split border nearest to `(x, y)` within
    /// `tolerance`, if there is one. `bounds` is the area the panes fill, in
    /// the front end's own units (cells for the TUI, points for the GUI).
    pub fn start_divider_drag(&mut self, bounds: URect, x: f32, y: f32, tolerance: f32) -> bool {
        let layout = self.layout.effective_layout();
        let hit = layout.dividers(bounds).into_iter().find(|d| {
            let c = d.container;
            match d.direction {
                SplitDirection::Horizontal => (x - d.at).abs() <= tolerance && y >= c.y && y <= c.y + c.h,
                SplitDirection::Vertical => (y - d.at).abs() <= tolerance && x >= c.x && x <= c.x + c.w,
            }
        });
        // Zoomed: there's only one pane on screen, so nothing to drag.
        if self.layout.zoomed.is_some() {
            return false;
        }
        self.divider_drag = hit;
        self.divider_drag.is_some()
    }

    /// Whether a split border is being dragged.
    pub fn dragging_divider(&self) -> bool {
        self.divider_drag.is_some()
    }

    /// Move the dragged split border to follow the pointer.
    pub fn drag_divider(&mut self, x: f32, y: f32) {
        if let Some(d) = self.divider_drag.clone() {
            let at = match d.direction {
                SplitDirection::Horizontal => x,
                SplitDirection::Vertical => y,
            };
            if !self.layout.layout.move_divider(&d, at) {
                self.divider_drag = None;
            }
        }
    }

    pub fn end_divider_drag(&mut self) {
        self.divider_drag = None;
    }

    /// Give focus to `pane_id` (in the current tab).
    pub fn focus_pane(&mut self, pane_id: u64) {
        self.tab.focus_pane(pane_id);
    }

    // ---- Tabs ---------------------------------------------------------------

    /// How many tabs there are.
    pub fn tab_count(&self) -> usize {
        self.parked.len() + 1
    }

    /// Position of the tab on screen in the tab bar (0-based).
    pub fn active_tab_index(&self) -> usize {
        self.active_tab
    }

    /// Each tab's label in tab-bar order, with whether it's the one on
    /// screen. The label is the window title its focused program set
    /// (shells usually set it to the current command or folder), else the
    /// tab's name.
    pub fn tab_titles(&self) -> Vec<(String, bool)> {
        let label = |tab: &Tab| {
            if tab.named {
                return tab.name.clone();
            }
            tab.active_pane().map(|p| p.terminal.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| self.plain_title(tab))
        };
        let mut out: Vec<(String, bool)> = self.parked.iter().map(|slot| (label(&slot.tab), false)).collect();
        out.insert(self.active_tab, (label(&self.tab), true));
        out
    }

    /// A title for a shell that sets none: what's running, or the folder.
    fn plain_title(&self, tab: &Tab) -> String {
        let Some(id) = tab.active_pane().map(|p| p.id) else { return tab.name.clone() };
        if let Some(program) = self.running_in(id) {
            return program;
        }
        let folder = self.folder_of(id).unwrap_or_default();
        if std::env::var("HOME").is_ok_and(|h| h == folder) {
            return "~".into();
        }
        folder.rsplit('/').find(|part| !part.is_empty()).map(str::to_string).unwrap_or_else(|| tab.name.clone())
    }

    /// Open a new tab with one shell, right after the current one, and
    /// show it. It starts in the folder the current one is in.
    pub fn new_tab(&mut self, cols: u16, rows: u16) -> std::io::Result<()> {
        let folder = self.active_folder();
        self.new_tab_in(cols, rows, folder)
    }

    pub fn new_tab_in(&mut self, cols: u16, rows: u16, folder: Option<String>) -> std::io::Result<()> {
        let pane = spawn_shell(self.next_id, cols, rows, folder, &self.options)?;
        self.show_new_tab(pane, None, None);
        Ok(())
    }

    /// Open a tab running one program instead of a shell: an ssh
    /// connection, a kept session.
    pub fn new_program_tab(&mut self, name: &str, program: &str, args: &[String], cols: u16, rows: u16) -> std::io::Result<()> {
        let options = SpawnOptions { program: program.into(), args: args.to_vec(), ..Default::default() };
        let pane = spawn_program(self.next_id, cols, rows, &options, &self.options)?;
        self.show_new_tab(pane, Some(options), Some(name));
        Ok(())
    }

    fn show_new_tab(&mut self, pane: Pane, program: Option<SpawnOptions>, name: Option<&str>) {
        let pane_id = pane.id;
        self.next_id = self.next_id.max(pane_id) + 1;
        self.states.insert(pane_id, PaneState::new(program));
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = Tab::new(tab_id, name.map(str::to_string).unwrap_or_else(|| format!("shell {tab_id}")));
        tab.named = name.is_some();
        tab.add_pane(pane);
        let old = TabSlot {
            tab: std::mem::replace(&mut self.tab, tab),
            layout: std::mem::replace(&mut self.layout, LayoutState::new(Layout::leaf(pane_id))),
        };
        self.parked.insert(self.active_tab, old);
        self.active_tab += 1;
        self.leave_tab();
    }

    /// What belongs to the tab that was on screen: a held-back question is
    /// dropped with nothing sent, and so is an Enter that was waiting.
    fn leave_tab(&mut self) {
        self.prompt = PromptState::Normal;
        self.waiting_enter = None;
        self.divider_drag = None;
        self.broadcast = false;
        self.find = None;
    }

    pub fn rename_tab(&mut self, index: usize, name: &str) {
        if let Some(tab) = self.tab_at_mut(index) {
            tab.named = !name.trim().is_empty();
            if tab.named {
                tab.name = name.trim().to_string();
            }
        }
    }

    pub fn set_tab_color(&mut self, index: usize, color: Option<u8>) {
        if let Some(tab) = self.tab_at_mut(index) {
            tab.color = color;
        }
    }

    pub fn tab_color(&self, index: usize) -> Option<u8> {
        self.tab_at(index).and_then(|t| t.color)
    }

    /// Move the tab on screen to another place in the bar.
    pub fn move_tab(&mut self, to: usize) {
        self.active_tab = to.min(self.parked.len());
    }

    /// Open the tab closed last again: its folders and splits, new shells.
    pub fn reopen_tab(&mut self, cols: u16, rows: u16) {
        if let Some(tab) = self.closed.pop_back() {
            self.open_snapshot_tab(&tab, cols, rows);
        }
    }

    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    pub fn duplicate_tab(&mut self, cols: u16, rows: u16) {
        let copy = self.snapshot_tab(&self.tab, &self.layout);
        self.open_snapshot_tab(&copy, cols, rows);
    }

    fn snapshot_tab(&self, tab: &Tab, layout: &LayoutState) -> TabSnapshot {
        let ids: Vec<u64> = tab.panes().iter().map(|p| p.id).collect();
        let place = |id: u64| ids.iter().position(|i| *i == id).unwrap_or(0) as u64;
        TabSnapshot {
            name: tab.named.then(|| tab.name.clone()),
            color: tab.color,
            panes: ids.iter().map(|id| PaneSnapshot { folder: self.folder_of(*id), command: None }).collect(),
            layout: Some(snapshot::renumber(&layout.layout, &place)),
            active: tab.active_pane().map(|p| place(p.id) as usize).unwrap_or(0),
        }
    }

    /// Everything open now, for restoring later.
    pub fn snapshot(&self) -> Snapshot {
        let mut tabs: Vec<TabSnapshot> = self.parked.iter().map(|s| self.snapshot_tab(&s.tab, &s.layout)).collect();
        tabs.insert(self.active_tab, self.snapshot_tab(&self.tab, &self.layout));
        Snapshot { tabs, active: self.active_tab }
    }

    /// Open a saved arrangement next to what's there. With `replace`, the
    /// tabs open before are closed.
    pub fn restore(&mut self, saved: &Snapshot, cols: u16, rows: u16, replace: bool) {
        let before = self.tab_count();
        self.select_tab(before - 1);
        let opened = saved.tabs.iter().filter(|t| self.open_snapshot_tab(t, cols, rows)).count();
        if opened == 0 {
            return;
        }
        if replace {
            for _ in 0..before {
                self.select_tab(0);
                self.close_tab();
            }
            self.closed.clear();
            self.select_tab(saved.active);
        } else {
            self.select_tab(before + saved.active);
        }
    }

    fn open_snapshot_tab(&mut self, saved: &TabSnapshot, cols: u16, rows: u16) -> bool {
        let folder = |p: &PaneSnapshot| p.folder.clone().filter(|f| Path::new(f).is_dir());
        let Some(first) = saved.panes.first() else { return false };
        if self.new_tab_in(cols, rows, folder(first)).is_err() {
            return false;
        }
        let mut ids: Vec<u64> = self.active_pane_id().into_iter().collect();
        for p in &saved.panes[1..] {
            let id = self.next_id;
            if let Ok(pane) = spawn_shell(id, cols, rows, folder(p), &self.options) {
                self.next_id += 1;
                self.states.insert(id, PaneState::new(None));
                self.tab.add_pane(pane);
                ids.push(id);
            }
        }
        for (id, p) in ids.iter().zip(&saved.panes) {
            if let Some(command) = p.command.clone().filter(|c| !c.trim().is_empty()) {
                self.startup.push((*id, command));
            }
        }
        let layout = saved.layout.as_ref().filter(|_| ids.len() == saved.panes.len()).map(|l| snapshot::renumber(l, &|i| ids[i as usize])).or_else(|| Layout::preset(Preset::Grid, &ids));
        if let Some(layout) = layout {
            self.layout = LayoutState::new(layout);
        }
        if let Some(id) = ids.get(saved.active) {
            self.tab.focus_pane(*id);
        }
        if let Some(name) = &saved.name {
            self.rename_tab(self.active_tab, name);
        }
        self.tab.color = saved.color;
        true
    }

    /// Show tab `index` (0-based, tab-bar order). Out-of-range is ignored.
    pub fn select_tab(&mut self, index: usize) {
        if index == self.active_tab || index >= self.tab_count() {
            return;
        }
        let current = TabSlot {
            tab: std::mem::replace(&mut self.tab, Tab::new(0, "")),
            layout: std::mem::replace(&mut self.layout, LayoutState::new(Layout::leaf(u64::MAX))),
        };
        self.parked.insert(self.active_tab, current);
        let next = self.parked.remove(index);
        self.tab = next.tab;
        self.layout = next.layout;
        self.active_tab = index;
        self.leave_tab();
    }

    pub fn next_tab(&mut self) {
        self.select_tab((self.active_tab + 1) % self.tab_count());
    }

    pub fn prev_tab(&mut self) {
        self.select_tab((self.active_tab + self.tab_count() - 1) % self.tab_count());
    }

    /// Close the tab on screen and every shell in it. Closing the last tab
    /// quits.
    pub fn close_tab(&mut self) {
        self.closed.push_back(self.snapshot_tab(&self.tab, &self.layout));
        if self.closed.len() > 20 {
            self.closed.pop_front();
        }
        for pane in self.tab.panes() {
            pane.hangup();
            self.pending_lines.remove(&pane.id);
            self.desynced_lines.remove(&pane.id);
            self.states.remove(&pane.id);
            if let Some(r) = self.runner.as_mut().filter(|r| r.pane == pane.id) {
                r.stop();
            }
        }
        if self.parked.is_empty() {
            self.should_quit = true;
            return;
        }
        let index = self.active_tab.min(self.parked.len() - 1);
        let next = self.parked.remove(index);
        self.tab = next.tab;
        self.layout = next.layout;
        self.active_tab = index;
        self.leave_tab();
    }

    // ---- Search -------------------------------------------------------------

    /// Search the active pane for what's in `find`, and show the hit.
    pub fn run_find(&mut self) {
        let Some(mut find) = self.find.take() else { return };
        if let Some(pane) = self.tab.active_pane_mut() {
            find.run(&pane.terminal);
            if let Some(hit) = find.hits.get(find.current) {
                pane.terminal.scroll_to_line(hit.line);
            }
        }
        self.find = Some(find);
    }

    pub fn find_step(&mut self, forward: bool) {
        let Some(mut find) = self.find.take() else { return };
        find.step(forward);
        if let (Some(hit), Some(pane)) = (find.hits.get(find.current), self.tab.active_pane_mut()) {
            pane.terminal.scroll_to_line(hit.line);
        }
        self.find = Some(find);
    }

    /// Select the current hit, for a front end with no colour of its own
    /// for it.
    pub fn select_find(&mut self) {
        let hit = self.find.as_ref().and_then(|f| f.hits.get(f.current)).copied();
        let Some(terminal) = self.tab.active_pane_mut().map(|p| &mut p.terminal) else { return };
        terminal.clear_selection();
        let Some(hit) = hit else { return };
        let Some(row) = hit.line.checked_sub(terminal.view_line_number(0)).filter(|r| *r < terminal.rows() as u64) else { return };
        terminal.start_selection(row as usize, hit.from, SelectionKind::Simple);
        terminal.extend_selection(row as usize, hit.to);
    }

    /// Jump to the prompt before (or after) the top of the view.
    pub fn jump_to_command(&mut self, back: bool) {
        let Some(pane) = self.tab.active_pane_mut() else { return };
        let t = &mut pane.terminal;
        let top = t.view_line_number(0);
        let mut lines: Vec<u64> = t.blocks.all().iter().map(|b| b.id).collect::<Vec<_>>().into_iter().filter_map(|id| t.block_line(id)).collect();
        lines.sort_unstable();
        let target = if back { lines.iter().rev().find(|&&l| l < top) } else { lines.iter().find(|&&l| l > top) };
        let bottom = t.grid().lines_pushed();
        if let Some(&line) = target {
            let wanted = bottom.saturating_sub(line) as isize;
            t.scroll_view(wanted - t.view_offset() as isize);
        }
    }
}

/// Take one pane out of a tab that keeps others.
fn close_in(tab: &mut Tab, layout: &mut LayoutState, id: u64) {
    if let Some(pane) = tab.close_pane(id) {
        pane.hangup();
    }
    let current = std::mem::replace(&mut layout.layout, Layout::Leaf(u64::MAX));
    if let Some(next) = current.close(id) {
        layout.layout = next;
    }
    if layout.zoomed == Some(id) {
        layout.unzoom();
    }
}

fn is_enter(key: Key, mods: Modifiers) -> bool {
    key == Key::Enter || (matches!(key, Key::Char('m' | 'j')) && mods.ctrl)
}

/// Start a shell pane with the user's settings. Always non-blocking: every
/// pane is polled by one loop, and a blocking read would stall them all.
fn spawn_shell(id: u64, cols: u16, rows: u16, folder: Option<String>, options: &Options) -> std::io::Result<Pane> {
    let shell = options.shell.clone().or_else(|| std::env::var("SHELL").ok()).filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let plain = || ut_shell::Launch { args: Vec::new(), env: vec![("TERM".into(), "xterm-256color".into()), ("COLORTERM".into(), "truecolor".into())] };
    // If the setup files can't be written the shell still has to open.
    let launch = options.shell_setup.as_deref().and_then(|dir| ut_shell::launch(&shell, dir).ok()).unwrap_or_else(plain);
    let mut env = launch.env;
    env.extend(options.env.iter().cloned());
    let home = || std::env::var("HOME").ok();
    let cwd = folder.filter(|f| Path::new(f).is_dir()).or_else(|| options.folder.clone()).or_else(home);
    let spawn = SpawnOptions { program: shell, args: launch.args, env, cwd };
    let mut pane = Pane::spawn_with(id, &spawn, cols, rows, PrivilegeContext::local_normal_user())?;
    pane.confirmation_threshold = options.threshold;
    pane.terminal.set_scrollback_limit(options.scrollback);
    pane.set_nonblocking(true)?;
    Ok(pane)
}

fn spawn_program(id: u64, cols: u16, rows: u16, program: &SpawnOptions, options: &Options) -> std::io::Result<Pane> {
    let mut spawn = program.clone();
    spawn.env.extend([("TERM".to_string(), "xterm-256color".to_string()), ("COLORTERM".to_string(), "truecolor".to_string())]);
    let mut pane = Pane::spawn_with(id, &spawn, cols, rows, PrivilegeContext::local_normal_user())?;
    pane.confirmation_threshold = options.threshold;
    pane.terminal.set_scrollback_limit(options.scrollback);
    pane.set_nonblocking(true)?;
    Ok(pane)
}

/// Build the report for a program that turned mouse reporting on, if this
/// kind of event is one its mode asks for.
fn mouse_report(mode: MouseMode, sgr: bool, ev: &MouseInput, col: usize, row: usize) -> Option<Vec<u8>> {
    let (button, action) = match ev.kind {
        MouseKind::Press(b) => (b, MouseAction::Press),
        MouseKind::Release(b) if mode != MouseMode::X10 => (b, MouseAction::Release),
        MouseKind::WheelUp if mode != MouseMode::X10 => (MouseButton::WheelUp, MouseAction::Press),
        MouseKind::WheelDown if mode != MouseMode::X10 => (MouseButton::WheelDown, MouseAction::Press),
        MouseKind::Drag(b) if matches!(mode, MouseMode::ButtonEvent | MouseMode::AnyEvent) => (b, MouseAction::Motion),
        MouseKind::Move if mode == MouseMode::AnyEvent => (MouseButton::None, MouseAction::Motion),
        _ => return None,
    };
    // X10 compatibility mode reports no modifier keys.
    let mods = if mode == MouseMode::X10 { Modifiers::none() } else { ev.mods };
    encode_mouse(button, action, col, row, mods, sgr)
}

fn summarize(report: &Report) -> Vec<String> {
    report.findings.iter().take(3).map(|f| format!("[{}] {}", f.risk, f.explanation)).collect()
}

/// Whether `key` mutates the shell's line buffer in a way the local
/// tracker cannot follow. These desync the tracker (Enter then requires
/// reading the line off the screen). Moving the cursor counts: what's typed
/// next goes into the middle of the line, while the tracker would add it to
/// the end, so `-rf x`, Home, `rm ` would look harmless. Escape counts too,
/// for shells in vi mode. Keys *not* listed here are F-keys or are already
/// tracked (chars, Backspace, Ctrl+C, Ctrl+U).
fn line_buffer_mutation(key: Key, mods: Modifiers) -> bool {
    match key {
        // History recall (replaces the whole line), completion (inserts
        // text), Delete (removes at cursor), Insert (overwrite mode).
        Key::Up | Key::Down | Key::Tab | Key::Delete | Key::Insert => true,
        // PageUp/PageDown are history keys in some shells (e.g. zsh).
        Key::PageUp | Key::PageDown => true,
        Key::Left | Key::Right | Key::Home | Key::End | Key::Escape | Key::Backspace => true,
        // Every other Ctrl letter edits, moves or searches in some shell;
        // Ctrl+L only clears the screen around the line.
        Key::Char(c) if mods.ctrl => !matches!(c, 'l' | 'c' | 'u'),
        // All other Alt/meta bindings are emacs word/line operations by
        // default (Alt+D, Alt+Backspace, …) — treat them as edits.
        _ => mods.alt,
    }
}

/// Load and verify one `<name>.so` against its sibling
/// `<name>.manifest.json`. Pulled out of `App::load_plugins_from_dir` so
/// each candidate's failure is independently caught (one malformed
/// manifest can't abort the whole directory scan).
///
/// # Safety
/// Executes native code from `path` once verification passes — same
/// caveat as `ut_plugin_loader::load_verified`.
unsafe fn load_one_plugin(path: &Path, keyring: &Keyring) -> Result<LoadedPlugin, String> {
    let manifest_path = path.with_extension("manifest.json");
    let manifest_bytes =
        std::fs::read(&manifest_path).map_err(|e| format!("missing/unreadable manifest {}: {e}", manifest_path.display()))?;
    let signed: SignedManifest = serde_json::from_slice(&manifest_bytes).map_err(|e| format!("malformed manifest: {e}"))?;
    ut_plugin_loader::load_verified(path, &signed, keyring).map_err(|e| e.to_string())
}

/// Turn a plugin's returned `PluginAction` into a human-readable log line.
/// `RunCommand`/`SuggestCommand` are deliberately never acted on here —
/// dynamic plugins have no write-access permission grant in this version,
/// so the strongest thing they can do is ask to be noticed, the same
/// "never execute silently" rule `ut-plugin-api::PluginContext` enforces
/// for in-process plugins.
fn record_plugin_action(messages: &mut Vec<String>, action: &PluginAction) {
    match action {
        PluginAction::None => {}
        PluginAction::ShowMessage(s) => messages.push(s.clone()),
        PluginAction::SuggestCommand(s) => messages.push(format!("plugin suggests (not run): {s}")),
        PluginAction::RunCommand(s) => messages.push(format!("plugin asked to run (not run — no permission grant): {s}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ut_safety::Risk;

    // App::new spawns a real shell, which is exactly what ut-session's own
    // tests do; these tests exercise the pure input/state logic on top of it.

    #[test]
    fn typed_characters_accumulate_in_pending_line() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        for c in "ls -la".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        assert_eq!(app.pending_lines.get(&id).unwrap(), "ls -la");
    }

    #[test]
    fn backspace_removes_last_character() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        for c in "abc".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Backspace, Modifiers::none());
        assert_eq!(app.pending_lines.get(&id).unwrap(), "ab");
    }

    #[test]
    fn ctrl_c_clears_pending_line() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        for c in "rm -rf".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Char('c'), Modifiers::ctrl());
        assert_eq!(app.pending_lines.get(&id).unwrap(), "");
    }

    #[test]
    fn enter_with_safe_line_forwards_and_clears() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        for c in "ls".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        assert_eq!(app.pending_lines.get(&id).unwrap(), "");
    }

    #[test]
    fn enter_with_destructive_line_triggers_confirmation() {
        let mut app = App::new(80, 24).unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));
    }

    #[test]
    fn confirming_with_n_cancels_and_returns_to_normal() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));
        app.handle_key(Key::Char('n'), Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        assert_eq!(app.pending_lines.get(&id).unwrap(), "");
    }

    #[test]
    fn confirming_ignores_unrelated_keys() {
        let mut app = App::new(80, 24).unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        let before = app.prompt.clone();
        app.handle_key(Key::Char('x'), Modifiers::none());
        assert_eq!(app.prompt, before); // still confirming, unaffected
    }

    /// Ctrl+M is byte-identical to Enter for a readline-based shell —
    /// forwarding it raw used to execute the line with no safety check at
    /// all. It must go through the same gate.
    #[test]
    fn ctrl_m_executes_the_line_through_the_gate() {
        let mut app = App::new(80, 24).unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Char('m'), Modifiers::ctrl());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));
    }

    #[test]
    fn ctrl_j_executes_the_line_through_the_gate() {
        let mut app = App::new(80, 24).unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Char('j'), Modifiers::ctrl());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));
    }

    /// A cancelled confirmation must not leave the command sitting in the
    /// shell's readline buffer: "n" erases the line there too (Ctrl+U),
    /// so the next bare Enter can't run what the user said no to.
    #[test]
    fn cancelling_a_confirmation_clears_the_pane_state() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        app.handle_key(Key::Escape, Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        assert_eq!(app.pending_lines.get(&id).unwrap(), "");
    }

    /// History recall (Up-arrow) replaces the shell's line invisibly —
    /// the local tracker can't know what's there, so Enter must ask the
    /// user instead of analyzing a stale guess (the old behavior analyzed
    /// the pre-recall line, a real bypass).
    #[test]
    fn enter_after_history_recall_requires_unknown_confirmation() {
        let mut app = App::new(80, 24).unwrap();
        for c in "echo typed".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Up, Modifiers::none());
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(matches!(app.prompt, PromptState::ConfirmingUnknown));
    }

    #[test]
    fn tab_completion_requires_unknown_confirmation_on_enter() {
        let mut app = App::new(80, 24).unwrap();
        for c in "cat /etc/pas".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Tab, Modifiers::none());
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(matches!(app.prompt, PromptState::ConfirmingUnknown));
    }

    /// Typing after a cursor move goes into the middle of the line, which
    /// the tracker can't follow, so it mustn't be trusted any more. What
    /// the app does then, with real shells, is in `tests/real_shells.rs`.
    #[test]
    fn a_cursor_move_stops_the_tracker_from_being_trusted() {
        for key in [Key::Left, Key::Right, Key::Home, Key::End, Key::Escape] {
            let mut app = App::new(80, 24).unwrap();
            app.handle_key(Key::Char('x'), Modifiers::none());
            app.handle_key(key, Modifiers::none());
            let id = app.active_pane_id().unwrap();
            assert!(app.desynced_lines.contains(&id), "{key:?}");
            assert!(!app.pending_lines.contains_key(&id));
        }
    }

    #[test]
    fn unknown_confirmation_confirm_resets_state() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        app.handle_key(Key::Up, Modifiers::none());
        app.handle_key(Key::Enter, Modifiers::none());
        app.handle_key(Key::Char('y'), Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        assert_eq!(app.pending_lines.get(&id).unwrap(), "");
    }

    #[test]
    fn unknown_confirmation_cancel_resets_state() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        app.handle_key(Key::Down, Modifiers::none());
        app.handle_key(Key::Enter, Modifiers::none());
        app.handle_key(Key::Char('n'), Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        assert_eq!(app.pending_lines.get(&id).unwrap(), "");
    }

    /// The pane's `confirmation_threshold` — the profile-driven
    /// "warning sensitivity" knob — must actually be used, not a hardcoded
    /// Medium in the gate. `sudo rm x` is a Medium `root-command` finding;
    /// at a Critical threshold it should pass without a prompt.
    #[test]
    fn pane_confirmation_threshold_is_respected() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        let pane = app.tab.panes_mut().iter_mut().find(|p| p.id == id).unwrap();
        pane.confirmation_threshold = Some(Risk::Critical);
        for c in "sudo rm x".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
    }

    /// End-to-end regression for the double-send bug: confirming used to
    /// re-send the whole line after the typed characters were already in
    /// the shell's buffer, so the shell received (and would have run)
    /// `sudo rm xsudo rm x`. Only the Enter keystroke may go out.
    ///
    /// Hermetic proof: the pane runs `sh -c 'cat > FILE'` — whatever bytes
    /// actually reach the child end up verbatim in FILE, so the test
    /// asserts on the *received* bytes, not on a screen echo (a
    /// canonical-mode PTY double-echoes input, which would drown the
    /// signal).
    #[test]
    fn confirmed_command_is_sent_once_not_doubled() {
        use std::time::Duration;
        let file = std::env::temp_dir().join(format!("ut-tui-confirm-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let script = format!("cat > {}", file.display());
        let mut app = App::new_with_command("/bin/sh", &["-c", &script], 80, 24).unwrap();
        for c in "sudo rm x".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));
        app.handle_key(Key::Char('y'), Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);

        // End the line so cat gets it, then send Ctrl+D (EOF) so cat
        // exits and flushes — via the same handle_key path a user types.
        app.handle_key(Key::Char('d'), Modifiers::ctrl());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            app.pump_all();
            if let Ok(contents) = std::fs::read_to_string(&file) {
                if contents.contains('\n') || std::time::Instant::now() > deadline {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let contents = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        assert_eq!(contents, "sudo rm x\n", "child must receive the line exactly once");
    }

    // ---- Tabs ---------------------------------------------------------------

    #[test]
    fn tabs_open_switch_and_close() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        let first = app.active_pane_id().unwrap();
        app.new_tab(40, 10).unwrap();
        assert_eq!(app.tab_count(), 2);
        assert_eq!(app.active_tab_index(), 1);
        let second = app.active_pane_id().unwrap();
        assert_ne!(first, second);
        app.prev_tab();
        assert_eq!(app.active_pane_id(), Some(first));
        app.next_tab();
        assert_eq!(app.active_pane_id(), Some(second));
        let titles = app.tab_titles();
        assert_eq!(titles.len(), 2);
        assert!(titles[1].1 && !titles[0].1);
        app.close_tab();
        assert_eq!(app.tab_count(), 1);
        assert_eq!(app.active_pane_id(), Some(first));
        assert!(!app.should_quit);
        app.close_tab();
        assert!(app.should_quit, "closing the last tab quits");
    }

    #[test]
    fn closing_the_last_pane_of_a_tab_closes_only_that_tab() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        app.new_tab(40, 10).unwrap();
        app.close_active();
        assert_eq!(app.tab_count(), 1);
        assert!(!app.should_quit);
    }

    #[test]
    fn background_tabs_keep_running() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        let first = app.active_pane_id().unwrap();
        app.new_tab(40, 10).unwrap();
        // Output for the hidden tab's pane still gets read.
        app.select_tab(0);
        for c in "abc".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.select_tab(1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            app.pump_all();
            let seen = app.parked[0].tab.panes().iter().find(|p| p.id == first).map(|p| p.terminal.plain_text()[0].contains("abc"));
            if seen == Some(true) || std::time::Instant::now() > deadline {
                assert_eq!(seen, Some(true));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    // ---- Paste --------------------------------------------------------------

    #[test]
    fn multi_line_paste_without_bracketed_mode_asks_first() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        app.paste("echo one\necho two\n");
        assert!(matches!(app.prompt, PromptState::ConfirmingPaste { .. }));
        app.handle_key(Key::Char('n'), Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        // Nothing was tracked as typed: the paste didn't go out.
        let id = app.active_pane_id().unwrap();
        assert!(app.pending_lines.get(&id).is_none_or(|l| l.is_empty()));
    }

    #[test]
    fn confirmed_multi_line_paste_marks_the_line_unknown() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        let id = app.active_pane_id().unwrap();
        app.paste("ls\npwd");
        app.handle_key(Key::Char('y'), Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
        assert!(app.desynced_lines.contains(&id));
    }

    #[test]
    fn never_ask_means_no_question_of_any_kind() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        app.apply_options(Options { threshold: None, type_to_confirm: true, ..Default::default() });
        let id = app.active_pane_id().unwrap();
        for text in ["rm -rf /", "ls\u{202E}gnp.exe", "rm -rf /\nls\n"] {
            app.paste(text);
            assert_eq!(app.prompt, PromptState::Normal, "pasting {text:?}");
            app.handle_key(Key::Enter, Modifiers::none());
            assert_eq!(app.prompt, PromptState::Normal, "Enter after {text:?}");
        }
        // Recalled lines, which the app can't follow, run at once too.
        app.handle_key(Key::Up, Modifiers::none());
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(app.prompt == PromptState::Normal && app.waiting_enter.is_none());
        app.type_command_in(id, "dd if=/dev/zero of=/dev/sda", true).ok();
        assert_eq!(app.prompt, PromptState::Normal);
    }

    #[test]
    fn one_line_paste_is_checked_on_enter() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        let id = app.active_pane_id().unwrap();
        app.paste("rm -rf /");
        assert_eq!(app.prompt, PromptState::Normal, "one line goes in without a question");
        assert_eq!(app.pending_lines.get(&id).unwrap(), "rm -rf /");
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));
    }

    #[test]
    fn paste_with_hidden_characters_asks_first() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        app.paste("ls\u{202E}gnp.exe");
        assert!(matches!(app.prompt, PromptState::ConfirmingPaste { .. }));
    }

    #[test]
    fn paste_cannot_break_out_of_bracketed_mode() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        let id = app.active_pane_id().unwrap();
        app.grid_for_mut(id).unwrap().feed(b"\x1b[?2004h");
        app.paste("echo hi\x1b[201~");
        // Escape characters in a paste are worth a question...
        assert!(matches!(app.prompt, PromptState::ConfirmingPaste { .. }));
        app.handle_key(Key::Char('y'), Modifiers::none());
        // ...and are stripped either way; what's tracked is what was sent.
        assert_eq!(app.pending_lines.get(&id).unwrap(), "echo hi[201~");
    }

    // ---- Mouse and scrollback ---------------------------------------------

    fn mouse(pane: u64, col: usize, row: isize, kind: MouseKind) -> MouseInput {
        MouseInput { pane, col, row, kind, mods: Modifiers::none(), clicks: 1 }
    }

    #[test]
    fn dragging_selects_and_release_returns_the_text() {
        let mut app = App::new_with_command("/bin/cat", &[], 20, 5).unwrap();
        let id = app.active_pane_id().unwrap();
        app.grid_for_mut(id).unwrap().feed(b"hello world");
        assert_eq!(app.handle_mouse(mouse(id, 0, 0, MouseKind::Press(MouseButton::Left))), None);
        app.handle_mouse(mouse(id, 4, 0, MouseKind::Drag(MouseButton::Left)));
        let copied = app.handle_mouse(mouse(id, 4, 0, MouseKind::Release(MouseButton::Left)));
        assert_eq!(copied.as_deref(), Some("hello"));
        assert_eq!(app.selection_text().as_deref(), Some("hello"));
        // A plain click clears it.
        app.handle_mouse(mouse(id, 2, 1, MouseKind::Press(MouseButton::Left)));
        app.handle_mouse(mouse(id, 2, 1, MouseKind::Release(MouseButton::Left)));
        assert_eq!(app.selection_text(), None);
    }

    #[test]
    fn double_click_selects_a_word() {
        let mut app = App::new_with_command("/bin/cat", &[], 30, 5).unwrap();
        let id = app.active_pane_id().unwrap();
        app.grid_for_mut(id).unwrap().feed(b"cd /var/log now");
        let mut ev = mouse(id, 6, 0, MouseKind::Press(MouseButton::Left));
        ev.clicks = 2;
        app.handle_mouse(ev);
        let copied = app.handle_mouse(mouse(id, 6, 0, MouseKind::Release(MouseButton::Left)));
        assert_eq!(copied.as_deref(), Some("/var/log"));
    }

    #[test]
    fn programs_that_want_the_mouse_get_it_unless_shift_is_held() {
        let mut app = App::new_with_command("/bin/cat", &[], 20, 5).unwrap();
        let id = app.active_pane_id().unwrap();
        app.grid_for_mut(id).unwrap().feed(b"hello\x1b[?1000h\x1b[?1006h");
        app.handle_mouse(mouse(id, 0, 0, MouseKind::Press(MouseButton::Left)));
        app.handle_mouse(mouse(id, 3, 0, MouseKind::Drag(MouseButton::Left)));
        assert_eq!(app.grid_for(id).unwrap().selection(), None, "reported, not selected");
        let mut ev = mouse(id, 0, 0, MouseKind::Press(MouseButton::Left));
        ev.mods.shift = true;
        app.handle_mouse(ev);
        let mut ev = mouse(id, 3, 0, MouseKind::Drag(MouseButton::Left));
        ev.mods.shift = true;
        app.handle_mouse(ev);
        assert_eq!(app.selection_text().as_deref(), Some("hell"));
    }

    #[test]
    fn wheel_scrolls_history_and_typing_returns_to_the_bottom() {
        let mut app = App::new_with_command("/bin/cat", &[], 20, 3).unwrap();
        let id = app.active_pane_id().unwrap();
        app.grid_for_mut(id).unwrap().feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
        app.handle_mouse(mouse(id, 0, 0, MouseKind::WheelUp));
        assert_eq!(app.grid_for(id).unwrap().view_offset(), WHEEL_LINES);
        app.handle_key(Key::Char('x'), Modifiers::none());
        assert_eq!(app.grid_for(id).unwrap().view_offset(), 0);
    }

    #[test]
    fn clicking_another_pane_focuses_it() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        let first = app.active_pane_id().unwrap();
        app.split_active(SplitDirection::Horizontal, 20, 10).unwrap();
        assert_ne!(app.active_pane_id(), Some(first));
        app.handle_mouse(mouse(first, 1, 1, MouseKind::Press(MouseButton::Left)));
        assert_eq!(app.active_pane_id(), Some(first));
    }

    #[test]
    fn split_border_can_be_dragged() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        app.split_active(SplitDirection::Horizontal, 20, 10).unwrap();
        let bounds = URect { x: 0.0, y: 0.0, w: 100.0, h: 20.0 };
        assert!(!app.start_divider_drag(bounds, 10.0, 5.0, 1.0), "nowhere near the border");
        assert!(app.start_divider_drag(bounds, 50.5, 5.0, 1.0));
        app.drag_divider(25.0, 5.0);
        app.end_divider_drag();
        let rects = app.layout.effective_layout().rects(bounds);
        assert!((rects[0].1.w - 25.0).abs() < 0.01);
    }

    #[test]
    fn program_clipboard_writes_are_collected() {
        let mut app = App::new_with_command("/bin/cat", &[], 20, 3).unwrap();
        let id = app.active_pane_id().unwrap();
        let payload = ut_grid::base64::encode(b"copied");
        app.grid_for_mut(id).unwrap().feed(format!("\x1b]52;c;{payload}\x07").as_bytes());
        assert_eq!(app.take_clipboard_writes(), vec!["copied".to_string()]);
        assert!(app.take_clipboard_writes().is_empty());
    }

    #[test]
    fn split_creates_second_pane_in_layout() {
        let mut app = App::new(80, 24).unwrap();
        app.split_active(SplitDirection::Horizontal, 40, 24).unwrap();
        assert_eq!(app.tab.panes().len(), 2);
        assert_eq!(app.layout.layout.leaves().len(), 2);
    }

    #[test]
    fn close_active_removes_pane_and_updates_layout() {
        let mut app = App::new(80, 24).unwrap();
        app.split_active(SplitDirection::Vertical, 80, 12).unwrap();
        assert_eq!(app.tab.panes().len(), 2);
        app.close_active();
        assert_eq!(app.tab.panes().len(), 1);
        assert!(!app.should_quit);
    }

    #[test]
    fn closing_last_pane_sets_should_quit() {
        let mut app = App::new(80, 24).unwrap();
        app.close_active();
        assert!(app.should_quit);
    }

    #[test]
    fn zoom_toggles_on_and_off() {
        let mut app = App::new(80, 24).unwrap();
        app.split_active(SplitDirection::Horizontal, 40, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        app.zoom_active();
        assert_eq!(app.layout.zoomed, Some(id));
        app.zoom_active();
        assert_eq!(app.layout.zoomed, None);
    }

    /// End-to-end proof that a real dynamically-loaded plugin actually
    /// sees commands and output through `App`, not just that
    /// `ut-plugin-loader` can load a `.so` in isolation (already covered
    /// by that crate's own tests). Builds the same fixture cdylib used
    /// there, signs it, trusts the signer, drops a `.so` +
    /// `.manifest.json` pair into a scratch directory, and drives `App`
    /// through its real `handle_key`/`pump_all` paths.
    #[test]
    fn loaded_plugin_is_notified_of_real_commands_and_output() {
        use std::time::Duration;
        use ut_plugin_signing::{hash_artifact, Manifest, PluginKeypair};

        let built_so = build_fixture_cdylib();

        let scratch = std::env::temp_dir().join(format!("ut-tui-plugin-test-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).unwrap();
        let so_path = scratch.join("echofix.so");
        std::fs::copy(&built_so, &so_path).unwrap();

        let bytes = std::fs::read(&so_path).unwrap();
        let keypair = PluginKeypair::generate();
        let manifest = Manifest {
            id: "echo-fixture".into(),
            name: "Echo Fixture".into(),
            version: "1.0.0".into(),
            author: "test".into(),
            requested_capabilities: vec!["read_output".into(), "read_commands".into()],
            artifact_sha256: hash_artifact(&bytes),
        };
        let signed = keypair.sign(manifest);
        std::fs::write(so_path.with_extension("manifest.json"), serde_json::to_vec(&signed).unwrap()).unwrap();

        let mut app = App::new(80, 24).unwrap();
        app.trust_plugin_publisher(&keypair.public_key_hex(), "official");
        let loaded = unsafe { app.load_plugins_from_dir(&scratch) };
        let _ = std::fs::remove_dir_all(&scratch);

        assert_eq!(loaded, 1);
        assert!(app.plugin_messages.iter().any(|m| m == "loaded plugin: echo-fixture"));

        for c in "deploy".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert!(
            app.plugin_messages.iter().any(|m| m == "plugin suggests (not run): echo: deploy"),
            "expected a plugin suggestion from on_command, got: {:?}",
            app.plugin_messages
        );

        // Give the real shell a moment to actually produce output, then
        // pump it through — this is a live /bin/sh, not a mock.
        std::thread::sleep(Duration::from_millis(200));
        app.pump_all();
        assert!(
            app.plugin_messages.iter().any(|m| m.starts_with("saw output: ")),
            "expected on_output to have fired at least once, got: {:?}",
            app.plugin_messages
        );
    }

    /// Builds `ut-plugin-loader-fixture` as a cdylib via a real `cargo
    /// build` subprocess, mirroring `ut-plugin-loader`'s own test helper —
    /// duplicated rather than shared because it's a handful of lines and
    /// pulling in a test-only cross-crate helper dependency isn't worth it.
    fn build_fixture_cdylib() -> std::path::PathBuf {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).expect("workspace root");

        let output = std::process::Command::new(env!("CARGO"))
            .args(["build", "-p", "ut-plugin-loader-fixture", "--lib"])
            .current_dir(workspace_root)
            .output()
            .expect("run cargo build for fixture crate");
        assert!(
            output.status.success(),
            "fixture cdylib build failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let target_dir = workspace_root.join("target/debug");
        for name in ["libut_plugin_loader_fixture.so", "libut_plugin_loader_fixture.dylib", "ut_plugin_loader_fixture.dll"] {
            let candidate = target_dir.join(name);
            if candidate.exists() {
                return candidate;
            }
        }
        panic!("built fixture crate but couldn't find its cdylib under {}", target_dir.display());
    }

    #[test]
    fn the_settings_file_decides_the_shell_and_the_check() {
        let o = Options::from_profile(&Default::default());
        assert!(o.type_to_confirm && o.shell_setup.is_some() && o.shell.is_none());
        assert_eq!((o.threshold, o.scrollback), (Some(Risk::Medium), 10_000));
        let p = ut_config::Profile {
            shell: Some("/no/such/shell".into()),
            starting_directory: Some("~/work".into()),
            warning_sensitivity: Some("typo".into()),
            shell_marks: Some(false),
            ..Default::default()
        };
        let o = Options::from_profile(&p);
        assert!(o.shell.is_none() && o.shell_setup.is_none());
        assert!(o.folder.unwrap().ends_with("/work"));
        assert_eq!(o.threshold, Some(Risk::Medium), "a typo never turns the questions off");
        let p = ut_config::Profile { warning_sensitivity: Some("never".into()), ..Default::default() };
        assert_eq!(Options::from_profile(&p).threshold, None);
    }
}
