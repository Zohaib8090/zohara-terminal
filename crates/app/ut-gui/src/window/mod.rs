//! The window: what it holds, and the order things happen in each frame.
//! Tabs, panes, the shell and every safety question are `ut_tui::App`'s,
//! shared with the text front end; this only draws them and passes input.

mod bars;
mod demo;
mod keys;
mod palette;
mod panes;
mod work;

pub use demo::Demo;

use crate::desktop;
use crate::frame;
use crate::lang::{self, f, t};
use crate::look::{self, c32};
use crate::pages::{self, Do, Page};
use crate::outside::{self, Ask, Tray};
use crate::settings::SettingsState;
use egui::{Rect, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ut_grid::CursorShape;
use ut_history::store::{Opened, Store};
use ut_theme::Theme;
use ut_tui::{App, Options};

/// The one thing that has the keyboard when no text field does.
pub(crate) fn terminal_id() -> egui::Id {
    egui::Id::new("terminal")
}

#[derive(Default)]
pub(crate) struct Pages {
    pub history: pages::history::History,
    pub workflows: pages::workflows::Workflows,
    pub ssh: pages::ssh::Ssh,
    pub sessions: pages::sessions::Sessions,
    pub packages: pages::packages::Packages,
    pub system: pages::system::System,
    pub learn: pages::learn::Learn,
    pub assistant: pages::assistant::Assistant,
    pub settings: pages::settings::Settings,
}

/// A yes-or-no question about the window's own things (closing a tab with
/// something running, deleting a workflow).
pub(crate) struct Question {
    pub text: String,
    pub yes: &'static str,
    pub then: After,
}

pub(crate) enum After {
    Do(Do),
    CloseTab(usize),
    ClosePane(u64),
    Quit,
}

pub struct GuiApp {
    pub(crate) app: App,
    pub(crate) settings: SettingsState,
    pub(crate) themes: Vec<Theme>,
    pub(crate) theme: Theme,
    /// What the look was last set up for; set up again when it differs.
    styled: Option<(Theme, bool)>,
    fonts_for: Option<String>,
    pub(crate) cell: Vec2,
    pub(crate) button_side: ut_theme::desktop::ButtonSide,
    desktop_read: Instant,

    pub(crate) sheet: Option<Page>,
    pub(crate) pages: Pages,
    pub(crate) files: pages::workflows::Files,
    history_locked: bool,
    pub(crate) question: Option<Question>,
    quitting: bool,
    /// Asked for from outside the window: see `outside`.
    asks: std::sync::mpsc::Receiver<Ask>,
    ask: std::sync::mpsc::Sender<Ask>,
    tray: Option<Tray>,
    /// This window comes down from the top of the screen.
    pub drop_down: bool,
    placed: bool,
    tray_tried: Option<bool>,
    textures: crate::paint::Textures,
    saved: bool,
    notice: Option<(String, Instant)>,
    notifier: ut_notify::NotificationCenter<desktop::Desktop>,
    pub(crate) flash: Option<Instant>,

    pub(crate) palette: palette::PaletteUi,
    pub(crate) find_text: String,
    pub(crate) keys: keys::Keys,
    pub(crate) mouse: panes::Mouse,
    /// Each pane's text area from the last frame.
    pub(crate) pane_text: HashMap<u64, Rect>,
    pub(crate) panes_rect: Rect,
    sizes: HashMap<u64, (u16, u16)>,
    pub(crate) renaming: Option<(usize, String)>,
    pub(crate) on_top: bool,
    /// The folder's Git branch, looked up again when the folder changes or
    /// a command has ended.
    branch: Option<(String, Option<String>)>,
    last_frame: Instant,
    safe: bool,
    demo: Demo,
    frames: u32,
}

/// The settings that decide how shells start.
fn options(s: &SettingsState, safe: bool) -> Options {
    let mut o = Options::from_profile(&s.to_profile());
    if safe {
        o.shell_setup = None;
    }
    o.audit_log = (s.keep_history && !safe).then(|| desktop::data_dir().join("confirmed-commands.log"));
    o
}

fn load_themes() -> Vec<Theme> {
    let mut themes = ut_theme::builtin();
    let files = std::fs::read_dir(desktop::config_dir().join("themes")).into_iter().flatten().flatten();
    let mut own: Vec<Theme> = files
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() < 256 * 1024))
        .filter_map(|e| {
            let name = e.path().file_stem()?.to_string_lossy().into_owned();
            ut_theme::import::import(&format!("own-{name}"), &std::fs::read_to_string(e.path()).ok()?).ok()
        })
        .collect();
    own.sort_by_key(|t| t.name.to_lowercase());
    themes.extend(own);
    themes
}

impl GuiApp {
    /// `folder` is where the first shell starts, if one was given.
    pub fn new(demo: Demo, safe: bool, folder: Option<String>) -> std::io::Result<Self> {
        let settings = if safe { SettingsState::safe() } else { SettingsState::load() };
        lang::set(&settings.language);
        let mut options = options(&settings, safe);
        let given = folder.is_some();
        options.folder = folder.or(options.folder).or_else(|| std::env::current_dir().ok().filter(|d| d != std::path::Path::new("/")).map(|d| d.to_string_lossy().into_owned()));
        let app = App::with_options(100, 30, options)?;
        let channel = std::sync::mpsc::channel();
        let mut gui = GuiApp {
            app,
            themes: load_themes(),
            theme: ut_theme::desktop::zohara_theme(),
            styled: None,
            fonts_for: None,
            cell: Vec2::ZERO,
            button_side: ut_theme::desktop::button_side(),
            desktop_read: Instant::now(),
            sheet: None,
            pages: Pages::default(),
            files: pages::workflows::Files::new(pages::workflows::folder(&desktop::config_dir())),
            history_locked: false,
            question: None,
            quitting: false,
            asks: channel.1,
            ask: channel.0,
            tray: None,
            drop_down: false,
            placed: false,
            tray_tried: None,
            textures: Default::default(),
            saved: false,
            notice: None,
            notifier: ut_notify::NotificationCenter::new(desktop::Desktop),
            flash: None,
            palette: Default::default(),
            find_text: String::new(),
            keys: Default::default(),
            mouse: Default::default(),
            pane_text: HashMap::new(),
            panes_rect: Rect::NOTHING,
            sizes: HashMap::new(),
            renaming: None,
            on_top: false,
            branch: None,
            last_frame: Instant::now(),
            safe,
            demo,
            frames: 0,
            settings,
        };
        gui.apply_settings();
        gui.open_history();
        if gui.settings.restore_tabs && !safe && !given {
            if let Some(saved) = std::fs::read_to_string(tabs_file()).ok().and_then(|t| ut_tui::snapshot::Snapshot::from_json(&t)) {
                gui.app.restore(&saved, 100, 30, true);
            }
        }
        if gui.settings.plugins && !safe {
            gui.load_plugins();
        }
        if safe {
            gui.say(t("Safe mode: default settings, nothing saved."));
        }
        Ok(gui)
    }

    /// Show something in the bottom line for a few seconds.
    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    pub(crate) fn current_notice(&self) -> Option<&str> {
        self.notice.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(8)).map(|(s, _)| s.as_str())
    }

    fn open_history(&mut self) {
        self.history_locked = false;
        self.app.history = None;
        if !self.settings.keep_history || self.safe {
            return;
        }
        match Store::open(history_file()) {
            Ok(Opened::Ready(s)) => self.app.history = Some(s),
            Ok(Opened::Locked(_)) => self.history_locked = true,
            Err(e) => self.say(f("The history could not be opened: {}", &[&e.to_string()])),
        }
    }

    fn load_plugins(&mut self) {
        let started = self.app.load_users_plugins();
        let failed = self.app.plugin_messages.iter().find(|m| m.starts_with("plugin not loaded")).cloned();
        self.say(failed.unwrap_or_else(|| f("{} plugins loaded", &[&started.to_string()])));
    }

    /// Carry the settings over to everything that's open.
    pub(crate) fn apply_settings(&mut self) {
        lang::set(&self.settings.language);
        self.theme = self.themes.iter().find(|t| t.id == self.settings.theme).cloned().unwrap_or_else(ut_theme::desktop::zohara_theme);
        let folder = self.app.options.folder.clone();
        let mut options = options(&self.settings, self.safe);
        options.folder = options.folder.or(folder);
        self.app.apply_options(options);
        self.cell = Vec2::ZERO;
        if self.settings.keep_history && self.app.history.is_none() && !self.history_locked || !self.settings.keep_history {
            self.open_history();
        }
    }

    fn dress_terminals(&mut self) {
        let rgb = |c: ut_theme::Rgb| (c.0, c.1, c.2);
        let colors = (rgb(self.theme.foreground), rgb(self.theme.background));
        let shape = [CursorShape::Block, CursorShape::Underline, CursorShape::Bar][self.settings.cursor_shape];
        let blink = self.settings.cursor_blink && !self.settings.reduced_motion;
        self.app.for_each_terminal(|t| {
            t.default_colors = colors;
            t.set_default_cursor(shape, blink);
        });
    }

    fn style(&mut self, ctx: &egui::Context) {
        // Follow a change made in Zohara Settings while the app is open.
        if self.settings.theme == "desktop" && self.desktop_read.elapsed() > Duration::from_secs(3) {
            self.desktop_read = Instant::now();
            self.theme = ut_theme::desktop::zohara_theme();
            self.button_side = ut_theme::desktop::button_side();
        }
        let want = (self.theme.clone(), self.settings.reduced_motion);
        if self.styled.as_ref() != Some(&want) {
            look::apply(ctx, &want.0, want.1);
            self.styled = Some(want);
        }
        if self.fonts_for.as_deref() != Some(self.settings.font_family.as_str()) {
            let own = Some(self.settings.font_family.as_str()).filter(|f| !f.is_empty());
            look::install_fonts(ctx, own);
            self.fonts_for = Some(self.settings.font_family.clone());
            // The fonts are there from the next frame on.
            self.cell = Vec2::ZERO;
            ctx.request_repaint();
        } else if self.cell == Vec2::ZERO {
            let font = egui::FontId::monospace(self.settings.font_size);
            let ppp = ctx.pixels_per_point();
            self.cell = ctx.fonts(|fonts| {
                // Over a hundred letters: one glyph's own width can be a
                // hair off the step between letters.
                let wide = fonts.layout_no_wrap("M".repeat(100), font.clone(), egui::Color32::WHITE).size().x / 100.0;
                let high = fonts.row_height(&font) * self.settings.line_spacing;
                egui::vec2(wide.max(1.0), ((high * ppp).round() / ppp).max(1.0))
            });
        }
    }

    pub(crate) fn font(&self) -> egui::FontId {
        egui::FontId::monospace(self.settings.font_size)
    }

    fn take_events(&mut self, ctx: &egui::Context) {
        let window_focused = self.last_frame.elapsed() < UNSEEN && ctx.input(|i| i.focused);
        for event in self.app.take_events() {
            match event {
                ut_tui::Event::CommandFinished { tab, block, .. } => {
                    self.branch = None;
                    let took = block.duration_ms().unwrap_or(0) / 1000;
                    let long = self.settings.notify_after > 0 && took >= u64::from(self.settings.notify_after);
                    if long && (!window_focused || tab != self.app.active_tab_index()) {
                        let (kind, title) = if block.failed() {
                            (ut_notify::Kind::CommandFailed, lang::raw("Command failed"))
                        } else {
                            (ut_notify::Kind::CommandFinished, lang::raw("Command finished"))
                        };
                        let body = format!("{} ({})", ut_secrets::redact(&block.command), ut_system::duration(took));
                        self.notifier.notify(kind, title, body);
                    }
                }
                ut_tui::Event::Bell { .. } => {
                    if matches!(self.settings.bell_style, 1 | 3) {
                        self.flash = Some(Instant::now());
                    }
                    if self.settings.bell_style >= 2 {
                        desktop::ring();
                    }
                    if !window_focused {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                    }
                }
                ut_tui::Event::WorkflowFinished { name, ok } => {
                    self.say(f(if ok { "\"{}\" is done." } else { "\"{}\" stopped before its end." }, &[&name]));
                }
                ut_tui::Event::Notice(text) => self.say(text),
            }
        }
        let writes = self.app.take_clipboard_writes();
        if let Some(text) = writes.into_iter().last().filter(|_| self.settings.allow_clipboard_write) {
            ctx.copy_text(text);
        }
    }

    pub(crate) fn copy(&mut self, ctx: &egui::Context, text: String) {
        let after = self.settings.clear_clipboard_after;
        if after > 0 && !desktop::clear_clipboard_later(text.clone(), after) {
            self.say(t("Copied. Clearing it later needs wl-clipboard or xclip."));
        }
        ctx.copy_text(text);
    }

    /// Everything that is lost by closing: asks first if a program runs.
    fn try_quit(&mut self) {
        let running: Vec<String> = (0..self.app.tab_count()).flat_map(|i| self.app.running_in_tab(i)).collect();
        if running.is_empty() || self.quitting {
            self.quitting = true;
            return;
        }
        self.question = Some(Question { text: f("Still running: {}. Close the window anyway?", &[&some(&running)]), yes: "Close", then: After::Quit });
    }

    pub(crate) fn try_close_tab(&mut self, index: usize) {
        let running = self.app.running_in_tab(index);
        if running.is_empty() {
            self.close_tab(index);
        } else {
            self.question = Some(Question { text: f("Still running in this tab: {}. Close it anyway?", &[&some(&running)]), yes: "Close", then: After::CloseTab(index) });
        }
    }

    pub(crate) fn try_close_pane(&mut self, id: u64) {
        match self.app.running_in(id) {
            Some(name) => self.question = Some(Question { text: f("Still running in this tab: {}. Close it anyway?", &[&name]), yes: "Close", then: After::ClosePane(id) }),
            None => self.app.close_pane(id),
        }
    }

    fn close_tab(&mut self, index: usize) {
        let active = self.app.active_tab_index();
        self.app.select_tab(index);
        self.app.close_tab();
        if active != index && !self.app.should_quit {
            self.app.select_tab(if active > index { active - 1 } else { active });
        }
    }

    pub(crate) fn answer(&mut self, ctx: &egui::Context, yes: bool) {
        let Some(q) = self.question.take().filter(|_| yes) else { return };
        match q.then {
            After::Do(d) => self.perform(ctx, d),
            After::CloseTab(i) => self.close_tab(i),
            After::ClosePane(id) => self.app.close_pane(id),
            After::Quit => self.quitting = true,
        }
    }

    pub(crate) fn open_page(&mut self, page: Page) {
        self.sheet = Some(page);
        match page {
            Page::Workflows => self.pages.workflows.reload(),
            Page::Sessions => self.pages.sessions.reload(),
            Page::Settings => self.themes = load_themes(),
            _ => {}
        }
    }

    pub(crate) fn toggle_page(&mut self, ctx: &egui::Context, page: Page) {
        if self.sheet == Some(page) {
            self.close_sheet(ctx);
        } else {
            self.open_page(page);
        }
    }

    pub(crate) fn close_sheet(&mut self, ctx: &egui::Context) {
        self.sheet = None;
        ctx.memory_mut(|m| m.request_focus(terminal_id()));
    }

    /// The size a new shell starts with, until the next frame fits it.
    pub(crate) fn size(&self) -> (u16, u16) {
        self.app.tab.active_pane().map(|p| (p.terminal.cols() as u16, p.terminal.rows() as u16)).unwrap_or((80, 24))
    }

    fn save_tabs(&self) {
        if self.settings.restore_tabs && !self.safe {
            let _ = ut_history::store::write_private(&tabs_file(), self.app.snapshot().to_json().as_bytes());
        }
    }
}

/// A few names, not a long list.
fn some(names: &[String]) -> String {
    let mut out = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 3 {
        out.push_str(&format!(" +{}", names.len() - 3));
    }
    out
}

pub(crate) fn history_file() -> PathBuf {
    desktop::data_dir().join("history")
}

fn tabs_file() -> PathBuf {
    desktop::data_dir().join("tabs.json")
}

/// The window as `eframe` sees it. The app itself is shared with the thread
/// that waits for output: Wayland stops asking a minimized or covered window
/// to draw, and its shells have to go on all the same.
pub struct Window(Arc<Mutex<GuiApp>>);

/// Without a frame for this long the window counts as unseen.
const UNSEEN: Duration = Duration::from_millis(400);

impl Window {
    pub fn new(mut app: GuiApp, drop_down: Option<std::os::unix::net::UnixListener>, ctx: &egui::Context) -> Window {
        if let Some(listener) = drop_down {
            app.drop_down = true;
            outside::listen(listener, app.ask.clone(), ctx.clone());
        }
        let app = Arc::new(Mutex::new(app));
        let (shared, ctx) = (Arc::downgrade(&app), ctx.clone());
        std::thread::spawn(move || {
            let locked = |app: &Arc<Mutex<GuiApp>>, work: &mut dyn FnMut(&mut GuiApp)| work(&mut app.lock().unwrap_or_else(|e| e.into_inner()));
            let mut fds: Vec<libc::pollfd> = Vec::new();
            loop {
                // SAFETY: `fds` is a valid array of that length. It only
                // asks whether there is something to read; a descriptor
                // closed meanwhile is reported as such and ignored.
                let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 100) } > 0;
                if ready {
                    ctx.request_repaint();
                    // Give the window time to read it, so this doesn't spin.
                    std::thread::sleep(Duration::from_millis(6));
                }
                let Some(app) = shared.upgrade() else { return };
                locked(&app, &mut |gui| {
                    if gui.last_frame.elapsed() > UNSEEN {
                        gui.go_on_unseen(&ctx);
                    }
                    fds = gui.app.output_fds().into_iter().map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
                });
            }
        });
        Window(app)
    }
}

impl eframe::App for Window {
    /// The window's corners are round, so what's behind them has to show.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    /// The window's size is kept, but not which field had the keyboard.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).frame(ctx);
    }
}

impl GuiApp {
    /// What has to happen while nobody can see the window.
    fn go_on_unseen(&mut self, ctx: &egui::Context) {
        self.app.pump_all();
        self.take_events(ctx);
        self.answer_asks(ctx);
        if self.app.should_quit {
            // The last shell has ended, and no frame is coming to close
            // the window in the usual way.
            self.save_tabs();
            std::process::exit(0);
        }
    }

    /// Hidden, not ended: its shells go on.
    pub(crate) fn hide(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    fn answer_asks(&mut self, ctx: &egui::Context) {
        if self.settings.tray != self.tray.is_some() && !self.safe && self.tray_tried != Some(self.settings.tray) {
            self.tray_tried = Some(self.settings.tray);
            self.tray = self.settings.tray.then(|| Tray::new(self.ask.clone(), ctx)).flatten();
        }
        if self.drop_down && self.frames > 1 && !std::mem::replace(&mut self.placed, true) {
            outside::show(ctx, Ask::Show, true);
        }
        while let Ok(ask) = self.asks.try_recv() {
            match ask {
                Ask::Toggle | Ask::Show => outside::show(ctx, ask, self.drop_down),
                Ask::NewWindow => self.act(ctx, "new-window"),
                Ask::Quit => {
                    self.try_quit();
                    if self.quitting {
                        self.save_tabs();
                        self.app.hang_up_all();
                        std::process::exit(0);
                    }
                    // Something is still running: the window asks.
                    outside::show(ctx, Ask::Show, self.drop_down);
                }
            }
        }
    }

    fn frame(&mut self, ctx: &egui::Context) {
        self.last_frame = Instant::now();
        self.dress_terminals();
        self.app.pump_all();
        self.take_events(ctx);
        self.answer_asks(ctx);
        self.style(ctx);

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.tray.is_some() || self.drop_down {
                self.hide(ctx);
            } else {
                self.try_quit();
            }
            if !self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }

        let on_edge = frame::resize_edges(ctx);
        self.play_demo(ctx);
        self.input(ctx, on_edge);

        let (maximized, fullscreen) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
        let radius = if maximized || fullscreen { 0.0 } else { frame::RADIUS };
        let window = c32(self.theme.window);
        let solid = self.settings.opacity;
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            ctx.screen_rect(),
            radius,
            if solid < 1.0 { window.gamma_multiply(solid) } else { window },
        );

        if !fullscreen {
            self.title_bar(ctx);
        }
        if self.settings.status_bar && !fullscreen {
            self.status_line(ctx, radius);
        }
        self.question_bar(ctx);
        if self.settings.key_bar {
            self.key_bar(ctx);
        }
        self.side_page(ctx, radius);
        self.central(ctx);
        self.draw_palette(ctx);

        self.frames += 1;
        if self.quitting || self.app.should_quit {
            if !std::mem::replace(&mut self.saved, true) {
                self.save_tabs();
                self.app.hang_up_all();
            }
            self.quitting = true;
            // A proper close, so the window's size is remembered.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let wait = if self.demo.is_running() || self.app.is_waiting() {
            Duration::from_millis(12)
        } else if self.app.runner.as_ref().is_some_and(|r| !r.is_finished()) {
            Duration::from_millis(50)
        } else if ctx.input(|i| i.focused) && !self.settings.reduced_motion {
            // Often enough for the blinking cursor.
            Duration::from_millis(265)
        } else {
            Duration::from_secs(1)
        };
        ctx.request_repaint_after(wait);
    }
}

/// The names of everything the palette can do, for the check that each is
/// translated.
#[doc(hidden)]
pub fn action_names() -> Vec<String> {
    work::ACTIONS.iter().map(|a| a.1.to_string()).collect()
}
