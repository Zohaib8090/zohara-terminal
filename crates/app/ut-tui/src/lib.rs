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

mod render;
mod ui;

pub use render::{grid_to_text, pane_border_style, terminal_to_text};
pub use ui::{draw, fit_panes, pane_areas, panes_area};

use std::collections::{HashMap, HashSet};
use std::path::Path;
use ut_grid::{MouseMode, SelectionKind, Terminal as GridTerminal};
use ut_input::{bracket_paste, encode, encode_mouse, sanitize_paste, EncodeModes, Key, Modifiers, MouseAction, MouseButton};
use ut_plugin_api::PluginAction;
use ut_plugin_loader::LoadedPlugin;
use ut_plugin_signing::{Keyring, SignedManifest};
use ut_safety::{PrivilegeContext, Report, Risk};
use ut_session::{Pane, Tab};
use ut_ui::{Direction as SplitDirection, Divider, Layout, LayoutState, Rect as URect};

/// What the UI should currently show for the active pane's input line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PromptState {
    #[default]
    Normal,
    /// A destructive-looking command is being held back; show `report` and
    /// wait for the user to confirm (send anyway) or cancel.
    Confirming { pending_line: String, report_summary: Vec<String> },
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
}

impl App {
    pub fn new(cols: u16, rows: u16) -> std::io::Result<Self> {
        let privilege = PrivilegeContext::local_normal_user();
        let pane = Pane::spawn(1, cols, rows, None, privilege.clone())?;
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
        let pane = Pane::spawn_command(1, program, args, cols, rows, None, privilege.clone())?;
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
        })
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
            let action = plugin.on_command(command);
            record_plugin_action(&mut self.plugin_messages, &action);
        }
    }

    fn active_pane_id(&self) -> Option<u64> {
        self.tab.active_pane().map(|p| p.id)
    }

    /// Pump all panes' output into their `Terminal`s. Call this on every
    /// tick/idle loop iteration; individual `Pane`s must already be in
    /// non-blocking mode (see `ut_session::Pane::set_nonblocking`) or this
    /// will stall on whichever pane has no output ready.
    pub fn pump_all(&mut self) {
        let mut buf = [0u8; 8192];
        let has_plugins = !self.plugins.is_empty();
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let parked = self.parked.iter_mut().flat_map(|slot| slot.tab.panes_mut().iter_mut());
        for pane in self.tab.panes_mut().iter_mut().chain(parked) {
            if has_plugins {
                if let Ok(Some(data)) = pane.pump_output_captured(&mut buf) {
                    if !data.is_empty() {
                        chunks.push(data.to_vec());
                    }
                }
            } else {
                let _ = pane.pump_output(&mut buf);
            }
        }
        for chunk in &chunks {
            let text = String::from_utf8_lossy(chunk);
            for plugin in &mut self.plugins {
                let action = plugin.on_output(&text);
                record_plugin_action(&mut self.plugin_messages, &action);
            }
        }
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
        let pane = Pane::spawn(new_id, cols, rows, None, self.privilege.clone())?;
        // Split panes must be non-blocking from birth, same as the initial
        // pane: they're polled by the same event loop, and a blocking fd
        // here stalls the whole loop on the first idle read. (The GUI
        // re-asserts this every frame as belt-and-braces; the TUI has no
        // per-frame hook, so the spawn site is the one place it can be
        // guaranteed.)
        pane.set_nonblocking(true)?;
        self.tab.add_pane(pane);
        self.tab.focus_pane(new_id);
        self.layout.layout.split(active_id, new_id, direction);
        Ok(())
    }

    pub fn close_active(&mut self) {
        let Some(active_id) = self.active_pane_id() else { return };
        if let Some(pane) = self.tab.close_pane(active_id) {
            pane.hangup();
        }
        self.pending_lines.remove(&active_id);
        let placeholder = Layout::Leaf(u64::MAX);
        let current = std::mem::replace(&mut self.layout.layout, placeholder);
        self.desynced_lines.remove(&active_id);
        match current.close(active_id) {
            Some(new_layout) => self.layout.layout = new_layout,
            None => self.close_tab(),
        }
        if self.layout.zoomed == Some(active_id) {
            self.layout.unzoom();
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
        if let PromptState::Confirming { pending_line, .. } = self.prompt.clone() {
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

        let Some(id) = self.active_pane_id() else { return };

        match key {
            Key::Char(c) if mods.is_none() => {
                self.pending_lines.entry(id).or_default().push(c);
                self.forward_raw(id, key, mods);
            }
            Key::Backspace => {
                if let Some(line) = self.pending_lines.get_mut(&id) {
                    line.pop();
                }
                self.forward_raw(id, key, mods);
            }
            Key::Char('c') if mods.ctrl => {
                self.pending_lines.insert(id, String::new());
                self.desynced_lines.remove(&id);
                self.forward_raw(id, key, mods);
            }
            Key::Char('u') if mods.ctrl => {
                self.pending_lines.insert(id, String::new());
                self.desynced_lines.remove(&id);
                self.forward_raw(id, key, mods);
            }
            Key::Enter => self.submit_active_line(id),
            Key::Char('m') if mods.ctrl => self.submit_active_line(id),
            Key::Char('j') if mods.ctrl => self.submit_active_line(id),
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
    /// accept-line to a readline-based shell). Uses the pane's own
    /// `confirmation_threshold` rather than a hardcoded level, so profile
    /// sensitivity settings actually apply.
    fn submit_active_line(&mut self, id: u64) {
        if self.desynced_lines.contains(&id) {
            // We don't know what the shell's buffer holds (shell-side
            // edits happened), so there is nothing to analyze — require an
            // explicit confirmation before the Enter reaches the shell.
            self.prompt = PromptState::ConfirmingUnknown;
            return;
        }
        let line = self.pending_lines.entry(id).or_default().clone();
        let threshold = self
            .tab
            .panes()
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.confirmation_threshold)
            .unwrap_or(Risk::Medium);
        let report = ut_safety::analyze(&line, &self.privilege);
        let blocks = report.highest_risk().map(|r| r >= threshold).unwrap_or(false);
        if blocks && !line.trim().is_empty() {
            self.prompt = PromptState::Confirming { pending_line: line, report_summary: summarize(&report) };
        } else {
            self.forward_raw(id, Key::Enter, Modifiers::none());
            self.pending_lines.insert(id, String::new());
            self.desynced_lines.remove(&id);
            if !line.trim().is_empty() {
                self.notify_plugins_of_command(&line);
            }
        }
    }

    /// A cancelled pending line was already forwarded to the shell char by
    /// char, so the shell's line editor still holds it. Send Ctrl+U
    /// (readline/ZLE kill-whole-line) to erase it there too — otherwise
    /// the "cancelled" command runs on the next bare Enter.
    fn cancel_pending_line(&mut self, id: u64) {
        self.forward_raw(id, Key::Char('u'), Modifiers::ctrl());
        self.pending_lines.insert(id, String::new());
        self.desynced_lines.remove(&id);
    }

    /// Send a line the user explicitly confirmed. The characters are
    /// already in the shell's editor (they were forwarded raw as typed), so
    /// only the Enter keystroke goes out — re-sending the text would make
    /// the shell execute the command twice (concatenated, as one line).
    fn send_confirmed_line(&mut self, line: &str) {
        let Some(id) = self.active_pane_id() else { return };
        if let Some(pane) = self.tab.panes_mut().iter_mut().find(|p| p.id == id) {
            let _ = pane.write_raw(b"\r");
        }
        self.pending_lines.insert(id, String::new());
        self.desynced_lines.remove(&id);
        if !line.trim().is_empty() {
            self.notify_plugins_of_command(line);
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
        let risky = report.highest_risk().is_some_and(|r| r >= threshold);
        if hidden || (multi_line && (!bracketed || risky)) {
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
            tab.active_pane().map(|p| p.terminal.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| tab.name.clone())
        };
        let mut out: Vec<(String, bool)> = self.parked.iter().map(|slot| (label(&slot.tab), false)).collect();
        out.insert(self.active_tab, (label(&self.tab), true));
        out
    }

    /// Open a new tab with one shell, right after the current one, and
    /// show it.
    pub fn new_tab(&mut self, cols: u16, rows: u16) -> std::io::Result<()> {
        let pane_id = self.next_id;
        let pane = Pane::spawn(pane_id, cols, rows, None, self.privilege.clone())?;
        pane.set_nonblocking(true)?;
        self.next_id += 1;
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = Tab::new(tab_id, format!("shell {tab_id}"));
        tab.add_pane(pane);
        let old = TabSlot {
            tab: std::mem::replace(&mut self.tab, tab),
            layout: std::mem::replace(&mut self.layout, LayoutState::new(Layout::leaf(pane_id))),
        };
        self.parked.insert(self.active_tab, old);
        self.active_tab += 1;
        self.prompt = PromptState::Normal;
        Ok(())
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
        // A held-back question belongs to the tab it was asked in; leaving
        // the tab cancels it (nothing is sent).
        self.prompt = PromptState::Normal;
        self.divider_drag = None;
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
        for pane in self.tab.panes() {
            pane.hangup();
            self.pending_lines.remove(&pane.id);
            self.desynced_lines.remove(&pane.id);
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
        self.prompt = PromptState::Normal;
        self.divider_drag = None;
    }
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
/// [`PromptState::ConfirmingUnknown`]); keys *not* listed here leave the
/// buffer's content alone (pure cursor moves, Escape, F-keys) or are
/// already tracked (chars, Backspace, Ctrl+C, Ctrl+U).
fn line_buffer_mutation(key: Key, mods: Modifiers) -> bool {
    match key {
        // History recall (replaces the whole line), completion (inserts
        // text), Delete (removes at cursor), Insert (overwrite mode).
        Key::Up | Key::Down | Key::Tab | Key::Delete | Key::Insert => true,
        // PageUp/PageDown are history keys in some shells (e.g. zsh).
        Key::PageUp | Key::PageDown => true,
        // Emacs bindings that edit unseen: Ctrl+R (search), Ctrl+W (kill
        // word back), Ctrl+K (kill to end), Ctrl+Y (yank), Ctrl+T (transpose).
        Key::Char('r') | Key::Char('w') | Key::Char('k') | Key::Char('y') | Key::Char('t') if mods.ctrl => true,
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

    /// Pure cursor moves don't change the buffer's content — moving within
    /// the line must not turn every later Enter into a confirmation.
    #[test]
    fn cursor_moves_do_not_desync_the_tracker() {
        let mut app = App::new(80, 24).unwrap();
        for c in "ls -la".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Left, Modifiers::none());
        app.handle_key(Key::Right, Modifiers::none());
        app.handle_key(Key::Enter, Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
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
    /// Medium in the gate. `sudo true` is a Medium `root-command` finding;
    /// at a Critical threshold it should pass without a prompt.
    #[test]
    fn pane_confirmation_threshold_is_respected() {
        let mut app = App::new(80, 24).unwrap();
        let id = app.active_pane_id().unwrap();
        let pane = app.tab.panes_mut().iter_mut().find(|p| p.id == id).unwrap();
        pane.confirmation_threshold = Risk::Critical;
        for c in "sudo true".chars() {
            app.handle_key(Key::Char(c), Modifiers::none());
        }
        app.handle_key(Key::Enter, Modifiers::none());
        assert_eq!(app.prompt, PromptState::Normal);
    }

    /// End-to-end regression for the double-send bug: confirming used to
    /// re-send the whole line after the typed characters were already in
    /// the shell's buffer, so the shell received (and would have run)
    /// `sudo truesudo true`. Only the Enter keystroke may go out.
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
        for c in "sudo true".chars() {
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
        assert_eq!(contents, "sudo true\n", "child must receive the line exactly once");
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
            requested_capabilities: vec![],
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
}
