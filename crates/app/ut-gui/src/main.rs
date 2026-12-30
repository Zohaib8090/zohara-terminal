//! Thin binary: owns the native window via `eframe`; all pane/session/
//! safety logic is `ut_tui::App` (shared with the TUI front end — see
//! `lib.rs`). Only rendering and input translation are new here.
//!
//! Also wires in `ut-palette` as a real Ctrl+P command palette over the
//! same split/close/zoom/quit actions the Ctrl+B prefix already exposes —
//! two input paths to the same `ut_tui::App` calls, not two
//! implementations of "what a split does".
//!
//! Verification flags (used in development, safe to leave in for anyone
//! else who wants to re-verify without a physical display):
//!   --screenshot <path>          save a PNG once the window has settled
//!   --exit-after-frames <n>      take the screenshot on frame n, then exit
//!   --auto-type "<text>"         type this into the active pane (then Enter)
//!                                 a few frames in, to prove keyboard input
//!                                 and PTY output both actually work
//!   --auto-split <horizontal|vertical>   split the active pane on frame 3
//!   --auto-split-frame <n>       split on frame n instead (after --auto-type's
//!                                 output, to see lines re-wrap)
//!   --auto-scroll <lines>        scroll the active pane back this far on
//!                                 frame 45, to see the scrollback view
//!   --open-palette "<query>"     open the command palette and type this
//!                                 query a few frames in, for screenshotting
//!                                 the palette itself without simulating a
//!                                 real Ctrl+P keypress through Xvfb
//!
//! Example, entirely headless:
//!   xvfb-run -a cargo run -p ut-gui -- --screenshot /tmp/out.png \
//!       --exit-after-frames 40 --auto-type 'echo gui-integration-ok'

use egui::{Color32, FontId, Key as EKey};
use std::collections::HashMap;
use std::path::PathBuf;
use ut_grid::CursorShape;
use ut_input::{Key as UtKey, Modifiers as UtMods, MouseButton};
use ut_palette::{Category, Palette, PaletteItem, PaletteState};
use ut_tui::{App, MouseInput, MouseKind, PromptState};
use ut_gui::look::c32;
use ut_gui::settings;
use ut_ui::{Direction as SplitDirection, Rect as URect};

/// How close (in points) the pointer must be to a split border to grab it.
const DIVIDER_GRAB: f32 = 5.0;

struct Args {
    screenshot: Option<PathBuf>,
    exit_after_frames: Option<u32>,
    auto_type: Option<String>,
    auto_split: Option<SplitDirection>,
    auto_split_frame: u32,
    auto_scroll: Option<isize>,
    open_palette: Option<String>,
    palette_confirm: bool,
    open_settings: bool,
}

fn parse_args() -> Args {
    let mut screenshot = None;
    let mut exit_after_frames = None;
    let mut auto_type = None;
    let mut auto_split = None;
    let mut auto_split_frame = 3;
    let mut auto_scroll = None;
    let mut open_palette = None;
    let mut palette_confirm = false;
    let mut open_settings = false;
    let raw: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < raw.len() {
        match raw[i].as_str() {
            "--screenshot" => {
                screenshot = raw.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            "--exit-after-frames" => {
                exit_after_frames = raw.get(i + 1).and_then(|s| s.parse().ok());
                i += 2;
            }
            "--auto-type" => {
                auto_type = raw.get(i + 1).cloned();
                i += 2;
            }
            "--auto-split" => {
                auto_split = match raw.get(i + 1).map(|s| s.as_str()) {
                    Some("horizontal") => Some(SplitDirection::Horizontal),
                    Some("vertical") => Some(SplitDirection::Vertical),
                    _ => None,
                };
                i += 2;
            }
            "--auto-split-frame" => {
                auto_split_frame = raw.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(3);
                i += 2;
            }
            "--auto-scroll" => {
                auto_scroll = raw.get(i + 1).and_then(|s| s.parse().ok());
                i += 2;
            }
            "--open-palette" => {
                open_palette = raw.get(i + 1).cloned();
                i += 2;
            }
            "--palette-confirm" => {
                palette_confirm = true;
                i += 1;
            }
            "--open-settings" => {
                open_settings = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    Args { screenshot, exit_after_frames, auto_type, auto_split, auto_split_frame, auto_scroll, open_palette, palette_confirm, open_settings }
}

fn build_palette() -> Palette {
    let mut palette = Palette::new();
    palette.set_items(vec![
        PaletteItem::new("settings", "Open Settings", Category::Setting).with_keyword("preferences"),
        PaletteItem::new("split-h", "Split Pane Horizontally", Category::Action).with_keyword("vsplit"),
        PaletteItem::new("split-v", "Split Pane Vertically", Category::Action).with_keyword("hsplit"),
        PaletteItem::new("close-pane", "Close Active Pane", Category::Action),
        PaletteItem::new("new-tab", "New Tab", Category::Action).with_keyword("tab"),
        PaletteItem::new("close-tab", "Close Tab", Category::Action),
        PaletteItem::new("next-tab", "Next Tab", Category::Action),
        PaletteItem::new("prev-tab", "Previous Tab", Category::Action),
        PaletteItem::new("toggle-zoom", "Toggle Zoom on Active Pane", Category::Action),
        PaletteItem::new("quit", "Quit Zohara Terminal", Category::Action),
    ]);
    palette.add_alias("h", "split-h");
    palette.add_alias("v", "split-v");
    palette
}

fn main() -> eframe::Result<()> {
    let args = parse_args();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1000.0, 640.0]).with_title("Zohara Terminal").with_min_inner_size([480.0, 300.0]).with_decorations(false).with_transparent(true),
        ..Default::default()
    };
    eframe::run_native(
        "Zohara Terminal",
        options,
        Box::new(move |cc| {
            ut_gui::look::install_fonts(&cc.egui_ctx, None);
            let app = App::new(100, 30).expect("spawn initial pane");
            for pane in app.tab.panes().iter() {
                let _ = pane; // sizes set at spawn; per-pane nonblocking set below via tab
            }
            Ok(Box::new(GuiApp::new(app, args)))
        }),
    )
}

struct GuiApp {
    app: App,
    theme: ut_theme::Theme,
    button_side: ut_theme::desktop::ButtonSide,
    styled: bool,
    prefix_pending: bool,
    font_size: f32,
    char_size: Option<egui::Vec2>,
    last_pane_sizes: HashMap<u64, (u16, u16)>,
    screenshot_path: Option<PathBuf>,
    exit_after_frames: Option<u32>,
    auto_type: Option<String>,
    auto_typed: bool,
    auto_split: Option<SplitDirection>,
    auto_split_frame: u32,
    auto_split_done: bool,
    auto_scroll: Option<isize>,
    frame_count: u32,
    screenshot_saved: bool,
    palette: Palette,
    palette_state: PaletteState,
    palette_open: bool,
    open_palette_arg: Option<String>,
    open_palette_done: bool,
    palette_confirm: bool,
    palette_confirm_done: bool,
    /// The terminal's own settings screen. `None` until first opened
    /// (loading the config file is deferred so normal startup stays free
    /// of disk I/O it doesn't need).
    settings: Option<settings::SettingsState>,
    settings_open: bool,
    /// Whether programs may set the clipboard with OSC 52 (a setting, off
    /// by default).
    allow_clipboard_write: bool,
    /// Last frame's layout, for mapping the mouse onto panes: the area all
    /// panes share, and each pane's text area and cell size.
    panes_rect: egui::Rect,
    pane_text: HashMap<u64, (egui::Rect, egui::Vec2)>,
    /// The pane a mouse press started in (drags keep selecting there).
    mouse_pane: Option<u64>,
    /// When and where the last left click was, and how many in a row.
    last_click: Option<(f64, egui::Pos2, u8)>,
    /// Trackpad scrolling arrives in points; collected until it adds up to
    /// a wheel notch.
    wheel_accum: f32,
}

impl GuiApp {
    fn new(mut app: App, args: Args) -> Self {
        for pane in app.tab.panes_mut() {
            let _ = pane.set_nonblocking(true);
        }
        GuiApp {
            app,
            theme: ut_theme::desktop::zohara_theme(),
            button_side: ut_theme::desktop::button_side(),
            styled: false,
            prefix_pending: false,
            font_size: 15.0,
            char_size: None,
            last_pane_sizes: HashMap::new(),
            screenshot_path: args.screenshot,
            exit_after_frames: args.exit_after_frames,
            auto_type: args.auto_type,
            auto_typed: false,
            auto_split: args.auto_split,
            auto_split_frame: args.auto_split_frame,
            auto_split_done: false,
            auto_scroll: args.auto_scroll,
            frame_count: 0,
            screenshot_saved: false,
            palette: build_palette(),
            palette_state: PaletteState::new(),
            palette_open: false,
            open_palette_arg: args.open_palette,
            open_palette_done: false,
            palette_confirm: args.palette_confirm,
            palette_confirm_done: false,
            settings: args.open_settings.then(settings::SettingsState::load),
            settings_open: args.open_settings,
            allow_clipboard_write: false,
            panes_rect: egui::Rect::NOTHING,
            pane_text: HashMap::new(),
            mouse_pane: None,
            last_click: None,
            wheel_accum: 0.0,
        }
        .with_saved_clipboard_setting()
    }

    /// Read the one setting that has to be known before the settings
    /// screen is ever opened.
    fn with_saved_clipboard_setting(mut self) -> Self {
        let state = self.settings.take().unwrap_or_else(settings::SettingsState::load);
        self.allow_clipboard_write = state.allow_clipboard_write;
        self.settings = Some(state);
        self
    }

    /// A new shell's first size: the active pane's, until the next frame
    /// fits it properly.
    fn active_size(&self) -> (u16, u16) {
        self.app.tab.active_pane().map(|p| (p.terminal.cols() as u16, p.terminal.rows() as u16)).unwrap_or((80, 24))
    }

    fn maybe_auto_open_palette(&mut self) {
        if let Some(query) = self.open_palette_arg.clone() {
            if self.frame_count == 3 && !self.open_palette_done {
                self.palette_open = true;
                self.palette_state.set_query(query);
                self.open_palette_done = true;
            } else if self.frame_count == 8 && self.palette_confirm && !self.palette_confirm_done {
                // Same confirm()/run_palette_action() path a real Enter
                // keypress takes in handle_palette_key — verifies the
                // palette can actually *do* something, not just filter.
                if let Some(id) = self.palette_state.confirm(&mut self.palette) {
                    self.run_palette_action(&id);
                }
                self.palette_open = false;
                self.palette_confirm_done = true;
            }
        }
    }

    fn run_palette_action(&mut self, id: &str) {
        match id {
            "split-h" => {
                let _ = self.app.split_active(SplitDirection::Horizontal, 50, 15);
            }
            "split-v" => {
                let _ = self.app.split_active(SplitDirection::Vertical, 50, 15);
            }
            "close-pane" => self.app.close_active(),
            "toggle-zoom" => self.app.zoom_active(),
            "new-tab" => {
                let (cols, rows) = self.active_size();
                let _ = self.app.new_tab(cols, rows);
            }
            "close-tab" => self.app.close_tab(),
            "next-tab" => self.app.next_tab(),
            "prev-tab" => self.app.prev_tab(),
            "quit" => self.app.should_quit = true,
            "settings" => self.open_settings(),
            _ => {}
        }
    }

    /// Open the settings screen, loading the config file on first use.
    /// The one entry point every settings path goes through (palette,
    /// Ctrl+Comma, `--open-settings`), so the state can never be shown
    /// without being loaded.
    fn open_settings(&mut self) {
        if self.settings.is_none() {
            self.settings = Some(settings::SettingsState::load());
        }
        // Reflect the live values the screen edits.
        if let Some(s) = self.settings.as_mut() {
            s.font_size = self.font_size;
        }
        self.settings_open = true;
    }

    /// Push the settings' current values into the running app: font size
    /// is a GUI-level setting; the warning sensitivity applies to every
    /// pane's confirmation gate right away (not just new panes).
    fn apply_settings(&mut self) {
        let Some(s) = self.settings.as_ref() else { return };
        self.font_size = s.font_size;
        self.allow_clipboard_write = s.allow_clipboard_write;
        self.char_size = None; // recomputed next frame
        let threshold = settings::sensitivity_risk(s.sensitivity);
        for pane in self.app.tab.panes_mut() {
            pane.confirmation_threshold = threshold;
        }
    }

    fn maybe_auto_split(&mut self) {
        if self.auto_split_done {
            return;
        }
        if let Some(direction) = self.auto_split {
            if self.frame_count == self.auto_split_frame {
                let _ = self.app.split_active(direction, 50, 15);
                self.auto_split_done = true;
            }
        }
    }

    fn maybe_auto_type(&mut self) {
        if self.auto_typed {
            return;
        }
        if let Some(text) = self.auto_type.clone() {
            if self.frame_count == 10 {
                for c in text.chars() {
                    self.app.handle_key(UtKey::Char(c), UtMods::none());
                }
                self.app.handle_key(UtKey::Enter, UtMods::none());
                self.auto_typed = true;
            }
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let (events, shift_held, now) = ctx.input(|i| (i.raw.events.clone(), i.modifiers.shift, i.time));
        let overlay_open = self.palette_open || self.settings_open;
        for event in &events {
            match event {
                // egui turns Ctrl+C / Ctrl+X / Ctrl+V (with or without
                // Shift) into these three events and sends no key event,
                // so this is the only place those keys can be seen.
                // Ctrl+Shift+C always copies; plain Ctrl+C copies when
                // text is selected and is the shell's interrupt otherwise.
                egui::Event::Copy => {
                    if overlay_open {
                        continue;
                    }
                    match self.app.selection_text() {
                        Some(text) => {
                            ctx.copy_text(text);
                            if !shift_held {
                                self.app.clear_selection();
                            }
                        }
                        None if !shift_held => self.dispatch_key(UtKey::Char('c'), UtMods::ctrl()),
                        None => {}
                    }
                }
                egui::Event::Cut => {
                    if !overlay_open {
                        self.dispatch_key(UtKey::Char('x'), UtMods::ctrl());
                    }
                }
                // Ctrl+Shift+V pastes (through the paste check); plain
                // Ctrl+V is the shell's own key (quoted insert in bash).
                egui::Event::Paste(text) => {
                    if self.palette_open {
                        for c in text.chars().filter(|c| !c.is_control()) {
                            self.palette_state.push_char(c);
                        }
                    } else if self.settings_open {
                    } else if shift_held {
                        self.app.paste(text);
                    } else {
                        self.dispatch_key(UtKey::Char('v'), UtMods::ctrl());
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    if !overlay_open {
                        let mods = UtMods { ctrl: modifiers.ctrl, alt: modifiers.alt, shift: modifiers.shift };
                        self.pointer_button(*pos, *button, *pressed, mods, now);
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    if !overlay_open {
                        let mods = ctx.input(|i| UtMods { ctrl: i.modifiers.ctrl, alt: i.modifiers.alt, shift: i.modifiers.shift });
                        let held = ctx.input(|i| {
                            if i.pointer.primary_down() {
                                Some(MouseButton::Left)
                            } else if i.pointer.secondary_down() {
                                Some(MouseButton::Right)
                            } else if i.pointer.middle_down() {
                                Some(MouseButton::Middle)
                            } else {
                                None
                            }
                        });
                        self.pointer_moved(*pos, held, mods);
                    }
                }
                egui::Event::MouseWheel { unit, delta, modifiers } => {
                    if !overlay_open {
                        let pos = ctx.input(|i| i.pointer.latest_pos());
                        let mods = UtMods { ctrl: modifiers.ctrl, alt: modifiers.alt, shift: modifiers.shift };
                        self.wheel(pos, *unit, delta.y, mods);
                    }
                }
                egui::Event::Text(text) => {
                    if self.palette_open {
                        for c in text.chars() {
                            self.palette_state.push_char(c);
                        }
                    } else {
                        for c in text.chars() {
                            self.dispatch_key(UtKey::Char(c), UtMods::none());
                        }
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    let mods = UtMods { ctrl: modifiers.ctrl, alt: modifiers.alt, shift: modifiers.shift };

                    if *key == EKey::P && mods.ctrl {
                        self.palette_open = !self.palette_open;
                        self.palette_state.clear();
                        continue;
                    }

                    // Ctrl+Comma opens/closes the settings screen from
                    // anywhere (the convention every settings dialog uses).
                    if *key == EKey::Comma && mods.ctrl {
                        if self.settings_open {
                            self.settings_open = false;
                        } else {
                            self.open_settings();
                        }
                        continue;
                    }

                    // The settings screen is modal for the keyboard: typing
                    // goes into its controls, not the shell underneath. Esc
                    // is the keyboard's back button (the mouse one is drawn
                    // in the window header).
                    if self.settings_open {
                        if *key == EKey::Escape {
                            self.settings_open = false;
                        }
                        continue;
                    }

                    if self.palette_open {
                        self.handle_palette_key(*key);
                        continue;
                    }

                    if self.window_shortcut(*key, mods) {
                        continue;
                    }

                    if let Some(k) = translate_key(*key) {
                        // Plain character keys arrive via Event::Text too;
                        // only forward Key-form chars when a modifier makes
                        // them meaningfully different (e.g. Ctrl+C).
                        if matches!(k, UtKey::Char(_)) && !mods.ctrl && !mods.alt {
                            continue;
                        }
                        self.dispatch_key(k, mods);
                    }
                }
                egui::Event::Screenshot { image, .. } => {
                    if let Some(path) = self.screenshot_path.clone() {
                        if !self.screenshot_saved {
                            if let Some(img) = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, image.as_raw().to_vec()) {
                                let _ = img.save(&path);
                            }
                            self.screenshot_saved = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Tab and scrolling shortcuts that belong to the window, not the
    /// shell. Returns true if `key` was one.
    fn window_shortcut(&mut self, key: EKey, mods: UtMods) -> bool {
        if self.app.prompt.is_prompting() {
            return false;
        }
        match key {
            EKey::T if mods.ctrl && mods.shift => {
                let (cols, rows) = self.active_size();
                let _ = self.app.new_tab(cols, rows);
            }
            EKey::W if mods.ctrl && mods.shift => self.app.close_tab(),
            EKey::Tab if mods.ctrl && mods.shift => self.app.prev_tab(),
            EKey::Tab if mods.ctrl => self.app.next_tab(),
            EKey::PageUp if mods.ctrl && !mods.shift => self.app.prev_tab(),
            EKey::PageDown if mods.ctrl && !mods.shift => self.app.next_tab(),
            EKey::PageUp if mods.shift => self.app.scroll_active(self.app.half_page()),
            EKey::PageDown if mods.shift => self.app.scroll_active(-self.app.half_page()),
            _ => return false,
        }
        true
    }

    /// The pane whose text area holds `pos`, with the cell it's over (the
    /// row can be outside the pane while dragging, so it's signed).
    fn cell_at(&self, pane: u64, pos: egui::Pos2) -> Option<(usize, isize)> {
        let (rect, cell) = self.pane_text.get(&pane)?;
        let col = ((pos.x - rect.min.x) / cell.x).floor().max(0.0) as usize;
        let row = ((pos.y - rect.min.y) / cell.y).floor() as isize;
        Some((col, row))
    }

    fn pane_under(&self, pos: egui::Pos2) -> Option<u64> {
        self.pane_text.iter().find(|(_, (rect, _))| rect.contains(pos)).map(|(id, _)| *id)
    }

    /// The area panes fill, in the layout's own coordinates.
    fn layout_bounds(&self) -> URect {
        URect { x: 0.0, y: 0.0, w: self.panes_rect.width(), h: self.panes_rect.height() }
    }

    fn pointer_button(&mut self, pos: egui::Pos2, button: egui::PointerButton, pressed: bool, mods: UtMods, now: f64) {
        let button = match button {
            egui::PointerButton::Primary => MouseButton::Left,
            egui::PointerButton::Secondary => MouseButton::Right,
            egui::PointerButton::Middle => MouseButton::Middle,
            _ => return,
        };
        if !pressed {
            if self.app.dragging_divider() {
                self.app.end_divider_drag();
                return;
            }
            if let Some(pane) = self.mouse_pane.take() {
                if let Some((col, row)) = self.cell_at(pane, pos) {
                    self.app.handle_mouse(MouseInput { pane, col, row, kind: MouseKind::Release(button), mods, clicks: 1 });
                }
            }
            return;
        }
        if !self.panes_rect.contains(pos) {
            return;
        }
        let local = pos - self.panes_rect.min;
        if button == MouseButton::Left && self.app.start_divider_drag(self.layout_bounds(), local.x, local.y, DIVIDER_GRAB) {
            return;
        }
        let Some(pane) = self.pane_under(pos) else {
            // On a pane's frame or header: just focus it.
            let rects = self.app.layout.effective_layout().rects(self.layout_bounds());
            if let Some((id, _)) = rects.iter().find(|(_, r)| local.x >= r.x && local.x < r.x + r.w && local.y >= r.y && local.y < r.y + r.h) {
                self.app.focus_pane(*id);
            }
            return;
        };
        let mut clicks = 1;
        if button == MouseButton::Left {
            if let Some((at, last_pos, n)) = self.last_click {
                if now - at < 0.4 && last_pos.distance(pos) < 4.0 {
                    clicks = (n % 3) + 1;
                }
            }
            self.last_click = Some((now, pos, clicks));
        }
        self.mouse_pane = Some(pane);
        if let Some((col, row)) = self.cell_at(pane, pos) {
            self.app.handle_mouse(MouseInput { pane, col, row, kind: MouseKind::Press(button), mods, clicks });
        }
    }

    fn pointer_moved(&mut self, pos: egui::Pos2, held: Option<MouseButton>, mods: UtMods) {
        if self.app.dragging_divider() {
            let local = pos - self.panes_rect.min;
            self.app.drag_divider(local.x, local.y);
            return;
        }
        let (pane, kind) = match (self.mouse_pane, held) {
            (Some(pane), Some(button)) => (pane, MouseKind::Drag(button)),
            _ => match self.pane_under(pos) {
                Some(pane) => (pane, MouseKind::Move),
                None => return,
            },
        };
        if let Some((col, row)) = self.cell_at(pane, pos) {
            self.app.handle_mouse(MouseInput { pane, col, row, kind, mods, clicks: 1 });
        }
    }

    fn wheel(&mut self, pos: Option<egui::Pos2>, unit: egui::MouseWheelUnit, dy: f32, mods: UtMods) {
        let Some(pos) = pos else { return };
        let Some(pane) = self.pane_under(pos) else { return };
        let cell_h = self.pane_text.get(&pane).map(|(_, c)| c.y).unwrap_or(16.0);
        // Convert to notches: a mouse wheel reports lines (one per notch),
        // a trackpad reports points.
        let notches = match unit {
            egui::MouseWheelUnit::Line => dy,
            egui::MouseWheelUnit::Page => dy * 3.0,
            egui::MouseWheelUnit::Point => dy / (cell_h * ut_tui::WHEEL_LINES as f32),
        };
        self.wheel_accum += notches;
        let Some((col, row)) = self.cell_at(pane, pos) else { return };
        while self.wheel_accum.abs() >= 1.0 {
            let up = self.wheel_accum > 0.0;
            self.wheel_accum -= self.wheel_accum.signum();
            let kind = if up { MouseKind::WheelUp } else { MouseKind::WheelDown };
            self.app.handle_mouse(MouseInput { pane, col, row, kind, mods, clicks: 1 });
        }
    }

    fn handle_palette_key(&mut self, key: EKey) {
        match key {
            EKey::Escape => self.palette_open = false,
            EKey::Backspace => self.palette_state.backspace(),
            EKey::ArrowDown => {
                let count = self.palette_state.visible_items(&self.palette).len();
                self.palette_state.move_down(count);
            }
            EKey::ArrowUp => self.palette_state.move_up(),
            EKey::Enter => {
                if let Some(id) = self.palette_state.confirm(&mut self.palette) {
                    self.run_palette_action(&id);
                }
                self.palette_open = false;
            }
            _ => {}
        }
    }

    fn dispatch_key(&mut self, key: UtKey, mods: UtMods) {
        if self.prefix_pending {
            self.prefix_pending = false;
            match key {
                UtKey::Char('"') => {
                    let _ = self.app.split_active(SplitDirection::Vertical, 50, 15);
                }
                UtKey::Char('-') => {
                    let _ = self.app.split_active(SplitDirection::Horizontal, 50, 15);
                }
                UtKey::Char('x') => self.app.close_active(),
                UtKey::Char('z') => self.app.zoom_active(),
                UtKey::Char('c') => {
                    let (cols, rows) = self.active_size();
                    let _ = self.app.new_tab(cols, rows);
                }
                UtKey::Char('n') => self.app.next_tab(),
                UtKey::Char('p') => self.app.prev_tab(),
                UtKey::Char('&') => self.app.close_tab(),
                UtKey::Char(d @ '1'..='9') => self.app.select_tab(d as usize - '1' as usize),
                UtKey::Char('q') => self.app.should_quit = true,
                UtKey::Char('b') if mods.ctrl => self.app.handle_key(UtKey::Char('b'), UtMods::ctrl()),
                _ => {}
            }
            return;
        }
        if key == UtKey::Char('b') && mods.ctrl {
            self.prefix_pending = true;
            return;
        }
        self.app.handle_key(key, mods);
        if let Some(pane) = self.app.tab.panes_mut().iter_mut().find(|_| true) {
            let _ = pane; // nonblocking already set at construction
        }
    }
}

fn translate_key(key: EKey) -> Option<UtKey> {
    Some(match key {
        EKey::Enter => UtKey::Enter,
        EKey::Backspace => UtKey::Backspace,
        EKey::Delete => UtKey::Delete,
        EKey::Tab => UtKey::Tab,
        EKey::Escape => UtKey::Escape,
        EKey::ArrowUp => UtKey::Up,
        EKey::ArrowDown => UtKey::Down,
        EKey::ArrowLeft => UtKey::Left,
        EKey::ArrowRight => UtKey::Right,
        EKey::Home => UtKey::Home,
        EKey::End => UtKey::End,
        EKey::PageUp => UtKey::PageUp,
        EKey::PageDown => UtKey::PageDown,
        EKey::Insert => UtKey::Insert,
        EKey::F1 => UtKey::Function(1),
        EKey::F2 => UtKey::Function(2),
        EKey::F3 => UtKey::Function(3),
        EKey::F4 => UtKey::Function(4),
        EKey::F5 => UtKey::Function(5),
        EKey::F6 => UtKey::Function(6),
        EKey::F7 => UtKey::Function(7),
        EKey::F8 => UtKey::Function(8),
        EKey::F9 => UtKey::Function(9),
        EKey::F10 => UtKey::Function(10),
        EKey::F11 => UtKey::Function(11),
        EKey::F12 => UtKey::Function(12),
        // Letters/digits/symbols: forwarded as Char via egui's key names so
        // Ctrl-combos (which don't produce an Event::Text) still work.
        other => {
            let name = other.name();
            if name.len() == 1 {
                UtKey::Char(name.chars().next().unwrap().to_ascii_lowercase())
            } else {
                return None;
            }
        }
    })
}

impl eframe::App for GuiApp {
    /// The window's corners are round, so what's behind them has to show.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Newly split panes start in blocking mode; a blocking read here
        // would freeze this single-threaded UI loop entirely (this is the
        // same class of bug ut-daemon hit and fixed the same way). Cheap
        // and idempotent to re-assert every frame rather than trying to
        // catch every place a pane gets added.
        for pane in self.app.tab.panes_mut() {
            let _ = pane.set_nonblocking(true);
        }
        self.app.pump_all();
        if !self.styled {
            ut_gui::look::apply(ctx, &self.theme, false);
            self.styled = true;
        }
        if !ut_gui::frame::resize_edges(ctx) {
            self.handle_input(ctx);
        }
        // Programs' clipboard writes (OSC 52): honoured only if the user
        // turned that on; always drained.
        let writes = self.app.take_clipboard_writes();
        if self.allow_clipboard_write {
            if let Some(text) = writes.into_iter().last() {
                ctx.copy_text(text);
            }
        }
        self.maybe_auto_split();
        if self.frame_count == 45 {
            if let Some(lines) = self.auto_scroll {
                self.app.scroll_active(lines);
            }
        }
        self.maybe_auto_type();
        self.maybe_auto_open_palette();

        if self.char_size.is_none() {
            let font_id = FontId::monospace(self.font_size);
            // Measured from real laid-out text, not from one glyph's
            // metrics: a single glyph's width can be a hair narrower than
            // the advance egui actually uses, and over 100 columns that
            // adds up to the label wrapping its last character onto an
            // extra line.
            let size = ctx.fonts(|f| {
                let wide = f.layout_no_wrap("M".repeat(100), font_id.clone(), Color32::WHITE).size().x / 100.0;
                let tall = f.layout_no_wrap("M\n".repeat(100), font_id.clone(), Color32::WHITE).size().y / 101.0;
                egui::vec2(wide.max(f.glyph_width(&font_id, ' ')), tall.max(f.row_height(&font_id)))
            });
            self.char_size = Some(size);
        }

        let confirming = self.app.prompt.is_prompting();

        let mut tab_action: Option<TabAction> = None;
        let window = ctx.screen_rect();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let radius = if maximized { 0.0 } else { ut_gui::frame::RADIUS };
        let painter = ctx.layer_painter(egui::LayerId::background());
        painter.rect_filled(window, radius, c32(self.theme.window));
        let bar_height = ut_gui::frame::TITLE_HEIGHT;
        egui::TopBottomPanel::top("titlebar").frame(egui::Frame::none()).exact_height(bar_height).show_separator_line(false).show(ctx, |ui| {
            let bar = ui.max_rect();
            ut_gui::frame::drag_area(ui, bar);
            let mut close = false;
            ut_gui::frame::window_buttons(ui, bar, self.button_side, &self.theme, &mut close);
            if close {
                self.app.should_quit = true;
            }
            let mut inner = bar.shrink2(egui::vec2(10.0, 0.0));
            match self.button_side {
                ut_theme::desktop::ButtonSide::Left => inner.min.x += ut_gui::frame::BUTTONS_WIDTH,
                ut_theme::desktop::ButtonSide::Right => inner.max.x -= ut_gui::frame::BUTTONS_WIDTH,
            }
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                for (i, (title, active)) in self.app.tab_titles().into_iter().enumerate() {
                    let response = ui.selectable_label(active, short_title(&title, 24)).on_hover_text(&title);
                    if response.clicked() {
                        tab_action = Some(TabAction::Select(i));
                    }
                    if response.middle_clicked() {
                        tab_action = Some(TabAction::Close(i));
                    }
                }
                if ui.button("+").on_hover_text("New tab (Ctrl+Shift+T)").clicked() {
                    tab_action = Some(TabAction::New);
                }
            });
        });
        match tab_action {
            Some(TabAction::Select(i)) => self.app.select_tab(i),
            Some(TabAction::Close(i)) => {
                self.app.select_tab(i);
                self.app.close_tab();
            }
            Some(TabAction::New) => {
                let (cols, rows) = self.active_size();
                let _ = self.app.new_tab(cols, rows);
            }
            None => {}
        }

        if confirming {
            self.draw_confirmation(ctx);
        }

        egui::CentralPanel::default().frame(egui::Frame::none().fill(c32(self.theme.background)).rounding(egui::Rounding { nw: 0.0, ne: 0.0, sw: radius, se: radius })).show(ctx, |ui| {
            self.draw_panes(ui);
        });

        self.draw_palette(ctx);
        if self.settings_open {
            self.draw_settings(ctx);
        }

        self.frame_count += 1;

        if let Some(path) = self.screenshot_path.clone() {
            let capture_frame = self.exit_after_frames.unwrap_or(20);
            if self.frame_count == capture_frame {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
            if self.screenshot_saved {
                let _ = path; // already written in handle_input
                std::process::exit(0);
            }
        } else if self.app.should_quit {
            std::process::exit(0);
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

impl GuiApp {
    fn draw_confirmation(&mut self, ctx: &egui::Context) {
        match &self.app.prompt {
            PromptState::Confirming { report_summary, .. } => {
                let summary = report_summary.clone();
                egui::TopBottomPanel::bottom("confirm").min_height(80.0).show(ctx, |ui| {
                    ui.colored_label(c32(self.theme.warning()), "Destructive command — send anyway? (y/n)");
                    for line in &summary {
                        ui.label(line);
                    }
                });
            }
            PromptState::ConfirmingUnknown => {
                egui::TopBottomPanel::bottom("confirm").min_height(80.0).show(ctx, |ui| {
                    ui.colored_label(
                        c32(self.theme.warning()),
                        "Line edited in the shell (history/completion/search) — contents unknown.",
                    );
                    ui.label("y = send Enter anyway, n = erase the line (Ctrl+U) and start over");
                });
            }
            PromptState::ConfirmingPaste { report_summary, .. } => {
                let summary = report_summary.clone();
                egui::TopBottomPanel::bottom("confirm").min_height(80.0).show(ctx, |ui| {
                    ui.colored_label(c32(self.theme.warning()), "Paste this into the shell? (y/n)");
                    for line in &summary {
                        ui.label(line);
                    }
                });
            }
            PromptState::Normal => {}
        }
    }

    /// The terminal's own settings window. The header carries the back
    /// button — the way back to the terminal, like every settings screen
    /// (Esc does the same from the keyboard).
    fn draw_settings(&mut self, ctx: &egui::Context) {
        // Actions collected inside the window closure and performed after
        // it returns (the closure borrows the settings state mutably, so
        // anything touching the rest of `self` has to wait).
        let mut close = false;
        let mut apply = false;
        egui::Window::new("settings")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("‹ Back").clicked() {
                        close = true;
                    }
                    ui.heading("Settings");
                });
                ui.separator();

                let Some(s) = self.settings.as_mut() else {
                    return;
                };

                ui.add_space(4.0);
                if ui.add(egui::Slider::new(&mut s.font_size, 8.0..=32.0).text("Font size")).changed() {
                    s.dirty = true;
                    apply = true;
                }
                ui.add_space(4.0);
                egui::ComboBox::from_label("Warning sensitivity")
                    .selected_text(settings::SENSITIVITY_LABELS[s.sensitivity])
                    .show_ui(ui, |ui| {
                        for (i, label) in settings::SENSITIVITY_LABELS.iter().enumerate() {
                            if ui.selectable_value(&mut s.sensitivity, i, *label).changed() {
                                s.dirty = true;
                                apply = true;
                            }
                        }
                    });
                ui.add_space(4.0);
                if ui
                    .checkbox(&mut s.allow_clipboard_write, "Let programs copy to the clipboard (OSC 52)")
                    .on_hover_text("Lets vim, tmux or a shell on another machine set your clipboard. Off by default: anything you open could otherwise replace what you copied. Programs can never read the clipboard.")
                    .changed()
                {
                    s.dirty = true;
                    apply = true;
                }
                if ui.button("Reset to defaults").clicked() {
                    s.font_size = 15.0;
                    s.sensitivity = 1;
                    s.allow_clipboard_write = false;
                    s.dirty = true;
                    apply = true;
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(s.dirty, egui::Button::new("Save")).clicked() {
                        s.save();
                    }
                    if let Some(status) = &s.status {
                        ui.label(egui::RichText::new(status).weak());
                    }
                });
            });
        if close {
            self.settings_open = false;
        }
        if apply {
            self.apply_settings();
        }
    }

    fn draw_palette(&mut self, ctx: &egui::Context) {        if !self.palette_open {
            return;
        }
        let items = self.palette_state.visible_items(&self.palette);
        let selected = self.palette_state.selected_index().min(items.len().saturating_sub(1));

        egui::Window::new("palette")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 60.0))
            .fixed_size(egui::vec2(440.0, 260.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Command Palette");
                    ui.weak("(Ctrl+P to close, type to search, Enter to run)");
                });
                ui.separator();
                ui.label(egui::RichText::new(format!("> {}", self.palette_state.query())).monospace().size(16.0));
                ui.separator();
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    if items.is_empty() {
                        ui.weak("No matching commands");
                    }
                    for (i, item) in items.iter().enumerate() {
                        let label = match &item.subtitle {
                            Some(sub) => format!("{}  —  {}", item.label, sub),
                            None => item.label.clone(),
                        };
                        let text = if i == selected {
                            egui::RichText::new(format!("▶ {label}")).color(c32(self.theme.accent)).strong()
                        } else {
                            egui::RichText::new(format!("  {label}"))
                        };
                        ui.label(text);
                    }
                });
            });
    }

    fn draw_panes(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        self.panes_rect = avail;
        self.pane_text.clear();
        // Show a resize pointer over a split border.
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            let local = pos - avail.min;
            let bounds = URect { x: 0.0, y: 0.0, w: avail.width(), h: avail.height() };
            let over = self.app.layout.effective_layout().dividers(bounds).into_iter().find(|d| match d.direction {
                SplitDirection::Horizontal => (local.x - d.at).abs() <= DIVIDER_GRAB && local.y >= d.container.y && local.y <= d.container.y + d.container.h,
                SplitDirection::Vertical => (local.y - d.at).abs() <= DIVIDER_GRAB && local.x >= d.container.x && local.x <= d.container.x + d.container.w,
            });
            if let Some(d) = over.filter(|_| self.app.layout.zoomed.is_none()) {
                ui.ctx().set_cursor_icon(match d.direction {
                    SplitDirection::Horizontal => egui::CursorIcon::ResizeHorizontal,
                    SplitDirection::Vertical => egui::CursorIcon::ResizeVertical,
                });
            } else if avail.contains(pos) && !self.palette_open && !self.settings_open {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
        }
        let active_id = self.app.tab.active_pane().map(|p| p.id);
        let effective = self.app.layout.effective_layout();
        let bounds = URect { x: 0.0, y: 0.0, w: avail.width(), h: avail.height() };
        let char_size = self.char_size.unwrap_or(egui::vec2(8.0, 16.0));
        let font_size = self.font_size;
        // Classic ~530ms on/off terminal cursor blink, driven off egui's own
        // clock rather than a timer we'd have to tick ourselves — repaint is
        // already requested every 16ms (see `update`), so this animates
        // smoothly for free.
        let blink_on = ((ui.input(|i| i.time) / 0.53) as i64).rem_euclid(2) == 0;

        for (pane_id, rect) in effective.rects(bounds) {
            let screen_rect = egui::Rect::from_min_size(avail.min + egui::vec2(rect.x, rect.y), egui::vec2(rect.w, rect.h));

            // The size this pane's text area has room for, measured inside
            // the frame below (after the header line) and applied after
            // drawing, so the shell is told exactly what fits.
            let mut wanted: Option<(u16, u16)> = None;

            let focused = Some(pane_id) == active_id;
            let stroke_color = if focused { c32(self.theme.accent) } else { c32(self.theme.line()) };

            ui.scope_builder(egui::UiBuilder::new().max_rect(screen_rect), |ui| {
                egui::Frame::none()
                    .stroke(egui::Stroke::new(if focused { 2.0_f32 } else { 1.0_f32 }, stroke_color))
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.set_min_size(screen_rect.size() - egui::vec2(12.0, 12.0));
                        if let Some(terminal) = self.app.grid_for(pane_id) {
                            let mut header = if terminal.title.is_empty() { format!("pane {pane_id}") } else { terminal.title.clone() };
                            if terminal.view_offset() > 0 {
                                header.push_str(&format!("   scrolled back {} of {} lines (Shift+PageDown or type to return)", terminal.view_offset(), terminal.scrollback_len()));
                            }
                            ui.label(egui::RichText::new(header).small().color(c32(self.theme.muted())));
                            let space = ui.available_size();
                            wanted = Some((
                                (space.x / char_size.x).floor().max(10.0) as u16,
                                (space.y / char_size.y).floor().max(3.0) as u16,
                            ));
                            let job = crate::render::terminal_to_layout_job(terminal, font_size, &self.theme);
                            // Never let egui wrap a row: wrapping is the
                            // terminal's job, and a wrapped row would push
                            // every row below it down.
                            let text_response = ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                            let grid = terminal.grid();
                            let cell = egui::vec2(
                                text_response.rect.width() / grid.cols.max(1) as f32,
                                text_response.rect.height() / grid.rows.max(1) as f32,
                            );
                            self.pane_text.insert(pane_id, (text_response.rect, cell));

                            let view_cursor = terminal.view_cursor();
                            let show_cursor = terminal.cursor_visible && (!terminal.cursor_blink || blink_on) && view_cursor.is_some();
                            if let (true, Some((cursor_col, cursor_row))) = (show_cursor, view_cursor) {
                                // Derived from the label's *actual* rendered
                                // size rather than the font-metrics-based
                                // `char_size` used for layout decisions
                                // elsewhere: egui's line spacing for a
                                // multi-row LayoutJob isn't guaranteed to
                                // equal `font.row_height()` exactly, and a
                                // small per-row drift compounds into a
                                // visibly wrong cursor row by the time you're
                                // a few lines down (caught by screenshot
                                // verification, not by eye).
                                let origin = text_response.rect.min;
                                let pos = egui::pos2(origin.x + cursor_col as f32 * cell.x, origin.y + cursor_row as f32 * cell.y);
                                let color =
                                    if focused { c32(self.theme.cursor) } else { c32(self.theme.muted()) };
                                let painter = ui.painter();
                                match terminal.cursor_shape {
                                    CursorShape::Block => {
                                        let rect = egui::Rect::from_min_size(pos, cell);
                                        if focused {
                                            painter.rect_filled(rect, 0.0_f32, color.gamma_multiply(0.45));
                                        } else {
                                            painter.rect_stroke(rect, 0.0_f32, egui::Stroke::new(1.0_f32, color));
                                        }
                                    }
                                    CursorShape::Underline => {
                                        let y = pos.y + cell.y - 2.0_f32;
                                        painter.line_segment(
                                            [egui::pos2(pos.x, y), egui::pos2(pos.x + cell.x, y)],
                                            egui::Stroke::new(2.0_f32, color),
                                        );
                                    }
                                    CursorShape::Bar => {
                                        painter.line_segment(
                                            [pos, egui::pos2(pos.x, pos.y + cell.y)],
                                            egui::Stroke::new(2.0_f32, color),
                                        );
                                    }
                                }
                            }
                        }
                    });
            });
            if let Some((cols, rows)) = wanted {
                if self.last_pane_sizes.get(&pane_id) != Some(&(cols, rows)) {
                    if let Some(pane) = self.app.tab.panes_mut().iter_mut().find(|p| p.id == pane_id) {
                        let _ = pane.resize(cols, rows);
                    }
                    self.last_pane_sizes.insert(pane_id, (cols, rows));
                }
            }
        }
    }
}

mod render {
    pub use ut_gui::render::terminal_to_layout_job;
}

/// A click in the tab bar, applied after the bar is drawn.
enum TabAction {
    Select(usize),
    Close(usize),
    New,
}

fn short_title(title: &str, max: usize) -> String {
    if title.chars().count() <= max {
        title.to_string()
    } else {
        let mut out: String = title.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}
