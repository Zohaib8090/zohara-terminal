//! Carrying out what the menu, the palette and the pages ask for.

use super::{history_file, GuiApp};
use crate::desktop;
use crate::export::{self, Format};
use crate::lang::{f, t};
use crate::pages::{Do, Page};
use ut_daemon::{client, Request};
use ut_history::store::Store;
use ut_ui::{Direction, Preset, Side};

/// Everything that can be done by name, for the palette: id and words.
/// Pages are added to these.
pub(crate) const ACTIONS: &[(&str, &str, &str)] = &[
    ("new-tab", "New tab", ""),
    ("new-window", "New window", ""),
    ("close-tab", "Close tab", ""),
    ("reopen-tab", "Open the closed tab again", "undo restore"),
    ("duplicate-tab", "Duplicate tab", "copy clone"),
    ("rename-tab", "Rename tab", "title"),
    ("next-tab", "Next tab", ""),
    ("previous-tab", "Previous tab", ""),
    ("split-right", "Split to the right", "vertical columns"),
    ("split-down", "Split below", "horizontal rows"),
    ("close-pane", "Close this pane", ""),
    ("zoom", "Show only this pane", "maximize zoom"),
    ("arrange-columns", "Panes side by side", "layout preset"),
    ("arrange-rows", "Panes on top of each other", "layout preset"),
    ("arrange-main", "One large pane, the rest beside it", "layout preset main"),
    ("arrange-grid", "Panes in a grid", "layout preset tiled"),
    ("move-left", "Move this pane left", "swap"),
    ("move-right", "Move this pane right", "swap"),
    ("move-up", "Move this pane up", "swap"),
    ("move-down", "Move this pane down", "swap"),
    ("broadcast", "Type into every pane of this tab, or stop", "broadcast synchronize"),
    ("private", "Keep nothing typed in this pane, or keep it again", "private incognito"),
    ("find", "Search", "find"),
    ("copy", "Copy", ""),
    ("select-all", "Select everything", ""),
    ("previous-command", "Go to the previous command", "jump prompt"),
    ("next-command", "Go to the next command", "jump prompt"),
    ("save-text", "Save everything here as text", "export"),
    ("save-html", "Save everything here as a web page", "export html colour"),
    ("larger", "Larger text", "zoom font"),
    ("smaller", "Smaller text", "zoom font"),
    ("normal-size", "Normal text size", "zoom font reset"),
    ("full-screen", "Full screen", ""),
    ("on-top", "Keep on top, or stop", "always above"),
    ("small-window", "Small window that stays on top", "mini picture"),
    ("open-folder", "Open this folder in the file manager", "files"),
    ("quit", "Close the window", "quit exit"),
];

impl GuiApp {
    /// Do one of [`ACTIONS`] or open a page.
    pub(crate) fn act(&mut self, ctx: &egui::Context, id: &str) {
        if let Some(page) = Page::ALL.into_iter().find(|p| p.id() == id) {
            self.open_page(page);
            return;
        }
        let (cols, rows) = self.size();
        let split = |gui: &mut GuiApp, d: Direction| {
            if let Err(e) = gui.app.split_active(d, cols, rows) {
                gui.say(f("A new shell could not be started: {}", &[&e.to_string()]));
            }
        };
        let side = |id: &str| match id.rsplit('-').next() {
            Some("left") => Side::Left,
            Some("right") => Side::Right,
            Some("up") => Side::Up,
            _ => Side::Down,
        };
        match id {
            "focus-left" | "focus-right" | "focus-up" | "focus-down" => self.app.focus_side(side(id)),
            "resize-left" | "resize-right" | "resize-up" | "resize-down" => self.app.resize_pane(side(id)),
            "scroll-up" => self.app.scroll_active(self.app.half_page()),
            "scroll-down" => self.app.scroll_active(-self.app.half_page()),
            "paste" => self.request_paste(ctx),
            "new-tab" => self.new_tab(),
            "new-window" => {
                let mut c = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "ut-gui".into()));
                if let Some(folder) = self.app.active_folder() {
                    c.arg("--folder").arg(folder);
                }
                match c.spawn() {
                    Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
                    Err(e) => self.say(e.to_string()),
                }
            }
            "close-tab" => self.try_close_tab(self.app.active_tab_index()),
            "reopen-tab" => self.app.reopen_tab(cols, rows),
            "duplicate-tab" => self.app.duplicate_tab(cols, rows),
            "rename-tab" => {
                let i = self.app.active_tab_index();
                self.renaming = Some(super::bars::Renaming::new(i, self.app.tab_titles().get(i).map_or("", |x| &x.0)));
            }
            "next-tab" => self.app.next_tab(),
            "previous-tab" => self.app.prev_tab(),
            "split-right" => split(self, Direction::Horizontal),
            "split-down" => split(self, Direction::Vertical),
            "close-pane" => {
                if let Some(id) = self.app.active_pane_id() {
                    self.try_close_pane(id);
                }
            }
            "zoom" => self.app.zoom_active(),
            "arrange-columns" => self.app.arrange(Preset::Columns),
            "arrange-rows" => self.app.arrange(Preset::Rows),
            "arrange-main" => self.app.arrange(Preset::MainLeft),
            "arrange-grid" => self.app.arrange(Preset::Grid),
            "move-left" => self.app.move_pane(Side::Left),
            "move-right" => self.app.move_pane(Side::Right),
            "move-up" => self.app.move_pane(Side::Up),
            "move-down" => self.app.move_pane(Side::Down),
            "broadcast" => {
                self.app.broadcast = !self.app.broadcast && self.app.tab.panes().len() > 1;
                if self.app.tab.panes().len() < 2 {
                    self.say(t("Split the tab first."));
                }
            }
            "private" => self.app.toggle_private_pane(),
            "find" => {
                self.find_text.clear();
                self.app.find = Some(Default::default());
            }
            "copy" => {
                if let Some(text) = self.app.selection_text() {
                    self.copy(ctx, text);
                }
            }
            "select-all" => {
                if let Some(p) = self.app.tab.active_pane_mut() {
                    p.terminal.select_all();
                }
            }
            "previous-command" => self.app.jump_to_command(true),
            "next-command" => self.app.jump_to_command(false),
            "save-text" => self.save_output(None, Format::Text),
            "save-html" => self.save_output(None, Format::Html),
            "larger" | "smaller" | "normal-size" => {
                if let Some(pane) = self.app.active_pane_id() {
                    self.zoom_pane(pane, match id {
                        "larger" => Some(1.0),
                        "smaller" => Some(-1.0),
                        _ => None,
                    });
                }
            }
            "full-screen" => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
            }
            "on-top" => self.keep_on_top(ctx, !self.on_top),
            "small-window" => {
                self.keep_on_top(ctx, true);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(520.0, 320.0)));
            }
            "open-folder" => {
                if let Some(folder) = self.app.active_folder() {
                    desktop::open(&folder);
                }
            }
            "palette" => self.palette.open(),
            _ if id.starts_with("tab-") => {
                if let Some(n) = id[4..].parse::<usize>().ok().filter(|n| *n > 0) {
                    self.app.select_tab(n - 1);
                }
            }
            "quit" => self.try_quit(),
            _ => {}
        }
    }

    /// The text arrives as a paste event, and goes through the same check.
    pub(crate) fn request_paste(&mut self, ctx: &egui::Context) {
        self.mouse.pasting = true;
        ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }

    fn keep_on_top(&mut self, ctx: &egui::Context, on: bool) {
        self.on_top = on;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if on { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal }));
    }

    fn save_settings(&mut self) {
        if !self.safe {
            self.settings.save();
        }
    }

    pub(crate) fn perform(&mut self, ctx: &egui::Context, what: Do) {
        // Commands go to the terminal, so the keyboard follows them there.
        let to_terminal = matches!(what, Do::Type(_) | Do::Run(_) | Do::Program { .. } | Do::Workflow(_));
        match what {
            Do::Type(c) => self.type_or_say(&c, false),
            Do::Run(c) => self.type_or_say(&c, true),
            Do::Program { name, program, args } => {
                let (cols, rows) = self.size();
                if let Err(e) = self.app.new_program_tab(&name, &program, &args, cols, rows) {
                    self.say(e.to_string());
                }
            }
            Do::Copy(text) => self.copy(ctx, text),
            Do::Open(target) => {
                desktop::open(&target);
            }
            Do::Workflow(w) => {
                if let Err(e) = self.app.start_workflow(w) {
                    self.say(f("The workflow can't start: {}", &[&e]));
                }
            }
            Do::Notice(text) => self.say(text),
            Do::Settings(save) => {
                self.apply_settings();
                if save {
                    self.save_settings();
                }
            }
            Do::Ask { question, yes, then } => self.ask_first(question, yes, *then),
            Do::Page(p) => self.open_page(p),
            Do::DeleteWorkflow(name) => {
                if let Err(e) = self.files.delete(&name) {
                    self.say(e);
                }
                self.pages.workflows.reload();
            }
            Do::CloseSession(name) => {
                if let Err(e) = client::request(&client::socket_path(), &Request::Close { name }) {
                    self.say(e.to_string());
                }
                self.pages.sessions.reload();
            }
            Do::ClearHistory => self.with_history(Store::clear),
            Do::ForgetCommand(c) => self.with_history(|h| {
                h.history.clear_where(|e| e.command == c);
                h.rewrite()
            }),
            Do::StarCommand(c, on) => self.with_history(|h| {
                h.history.set_favorite(&c, on);
                h.rewrite()
            }),
            Do::ImportHistory => self.import_history(),
            Do::LockHistory(password) => {
                self.with_history(|h| h.encrypt(&password));
                self.say(t("The history now asks for this password when the terminal starts."));
            }
            Do::RemoveHistoryLock => self.with_history(Store::decrypt),
            Do::UnlockHistory(password) => match Store::unlock(history_file(), &password) {
                Ok(s) => {
                    self.app.history = Some(s);
                    self.history_locked = false;
                }
                Err(e) => self.say(e),
            },
            Do::ResetSettings => {
                self.settings.reset();
                self.apply_settings();
            }
            Do::SaveReport => {
                let version = env!("CARGO_PKG_VERSION").to_string();
                let marks = format!("{:?}", self.app.tab.active_pane().map(|p| p.terminal.blocks.state));
                let app = [("Version", version), ("Theme", self.theme.id.clone()), ("Font", self.settings.font_family.clone()), ("Shell marks", marks), ("Session", std::env::var("XDG_SESSION_TYPE").unwrap_or_default())];
                let report = ut_system::report::build(&app.map(|(k, v)| (k.to_string(), v)));
                self.save_file("terminal-report", "txt", &report);
            }
        }
        if to_terminal {
            ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
        }
    }

    fn type_or_say(&mut self, command: &str, submit: bool) {
        if let Err(why) = self.app.type_command(command, submit) {
            self.say(f("It can't be typed now: {}", &[&why]));
        }
    }

    fn with_history(&mut self, change: impl FnOnce(&mut Store) -> std::io::Result<()>) {
        if let Some(Err(e)) = self.app.history.as_mut().map(change) {
            self.say(f("The history could not be saved: {}", &[&e.to_string()]));
        }
    }

    fn import_history(&mut self) {
        let home = desktop::home();
        let mut added = 0;
        for file in [".bash_history", ".zsh_history", ".local/share/fish/fish_history"] {
            let Ok(bytes) = std::fs::read(home.join(file)) else { continue };
            if let Some(Ok(n)) = self.app.history.as_mut().map(|h| h.import(&String::from_utf8_lossy(&bytes))) {
                added += n;
            }
        }
        self.say(f("{} commands added", &[&added.to_string()]));
    }

    /// Save a command's output, or everything the pane has kept.
    pub(crate) fn save_output(&mut self, block: Option<u32>, format: Format) {
        let Some(terminal) = self.app.tab.active_pane().map(|p| &p.terminal) else { return };
        let (from, to, command) = match block {
            Some(id) => {
                let Some((from, to)) = terminal.block_output(id) else { return };
                (from, to, terminal.blocks.get(id).map(|b| b.command.clone()))
            }
            None => {
                let lines = terminal.lines();
                let (Some(a), Some(b)) = (lines.first(), lines.last()) else { return };
                (a.0, b.0 + 1, None)
            }
        };
        let text = export::lines(terminal, from, to, command.as_deref(), format, &self.theme);
        self.save_file("terminal-output", format.extension(), &text);
    }

    fn save_file(&mut self, stem: &str, extension: &str, text: &str) {
        let path = export::free_path(&desktop::documents(), stem, extension);
        match ut_history::store::write_private(&path, text.as_bytes()) {
            Ok(()) => self.say(f("Saved as {}", &[&desktop::short_path(&path.to_string_lossy())])),
            Err(e) => self.say(f("It could not be saved: {}", &[&e.to_string()])),
        }
    }
}
