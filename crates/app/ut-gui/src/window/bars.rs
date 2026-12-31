//! What surrounds the panes: the title bar with the tabs, the question
//! bar, the line at the bottom, the touch keys and the side pages.

use super::{After, GuiApp, Question};
use crate::desktop::short_path;
use crate::frame;
use crate::lang::{f, is_rtl, t};
use crate::look::c32;
use crate::pages::{self, Do, Page};
use crate::widgets::*;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Rounding, Sense, Stroke, Ui};
use std::time::Duration;
use ut_input::{Key, Modifiers};
use ut_theme::desktop::ButtonSide;
use ut_tui::PromptState;

const PLUS: f32 = 30.0;
const MENU: f32 = 62.0;
/// What a tab's colour takes beside its name.
const COLOR_MARK: f32 = 11.0;

/// What a click in the tab strip asks for, done after it's drawn.
enum TabDo {
    Select(usize),
    Close(usize),
    Move(usize),
    New,
    Rename(usize),
    Color(usize, Option<u8>),
    Duplicate(usize),
    CloseOthers(usize),
}

/// A tab's name being edited.
pub(crate) struct Renaming {
    pub tab: usize,
    pub text: String,
    before: String,
}

impl Renaming {
    pub fn new(tab: usize, name: &str) -> Renaming {
        Renaming { tab, text: name.to_string(), before: name.to_string() }
    }

    fn changed(&self) -> bool {
        self.text.trim() != self.before.trim()
    }
}

impl GuiApp {
    pub(crate) fn title_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("title").frame(egui::Frame::none()).exact_height(frame::TITLE_HEIGHT).show_separator_line(false).show(ctx, |ui| {
            let bar = ui.max_rect();
            frame::drag_area(ui, bar);
            let mut close = false;
            frame::window_buttons(ui, bar, self.button_side, &self.theme, &mut close);
            if close {
                self.try_quit();
            }
            let mut room = bar.shrink2(vec2(8.0, 0.0));
            match self.button_side {
                ButtonSide::Left => room.min.x += frame::BUTTONS_WIDTH,
                ButtonSide::Right => room.max.x -= frame::BUTTONS_WIDTH,
            }
            let menu = Rect::from_min_max(pos2(room.right() - MENU, bar.top()), pos2(room.right(), bar.bottom()));
            room.max.x -= MENU + 4.0;
            self.tab_strip(ui, room);
            self.menu_button(ui, menu);
        });
    }

    fn tab_strip(&mut self, ui: &mut Ui, room: Rect) {
        let titles = self.app.tab_titles();
        let font = FontId::proportional(13.5);
        let share = ((room.width() - PLUS) / titles.len() as f32).max(34.0);
        let mut x = room.left();
        let mut todo = None;
        let mut centers = Vec::new();
        for (i, (title, active)) in titles.iter().enumerate() {
            let natural = ui.fonts(|fonts| fonts.layout_no_wrap(title.clone(), font.clone(), Color32::WHITE).size().x) + 48.0 + if self.app.tab_color(i).is_some() { COLOR_MARK } else { 0.0 };
            // As long as there's room no usual name is cut.
            let width = natural.clamp(84.0, 340.0).min(share);
            // The open tab reaches down into the terminal and has its
            // colour: the sheet of paper that's on top.
            let rect = Rect::from_min_max(pos2(x, room.top() + 7.0), pos2(x + width, room.bottom()));
            x += width + 2.0;
            centers.push(rect.center().x);
            let id = ui.id().with(("tab", i));
            let r = ui.interact(rect, id, Sense::click_and_drag());
            r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, *active, title));
            let p = ui.painter().with_clip_rect(rect.intersect(room));
            let round = Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 };
            if *active {
                p.rect_filled(rect, round, c32(self.theme.background));
            } else if r.hovered() {
                p.rect_filled(rect, round, c32(self.theme.raised()));
            }
            if r.has_focus() {
                p.rect_stroke(rect.shrink(1.0), round, Stroke::new(1.5_f32, c32(self.theme.accent)));
            }
            let mut left = rect.left() + 12.0;
            if let Some(color) = self.app.tab_color(i) {
                p.rect_filled(Rect::from_center_size(pos2(left + 2.0, rect.center().y), vec2(4.0, 14.0)), 2.0, c32(self.theme.ansi[color as usize & 15]));
                left += COLOR_MARK;
            }
            let show_close = (r.contains_pointer() || *active) && width > 70.0;
            let text_end = rect.right() - if show_close { 26.0 } else { 10.0 };
            if self.renaming.as_ref().is_some_and(|r| r.tab == i) {
                self.rename_field(ui, Rect::from_min_max(pos2(left - 4.0, rect.top() + 4.0), pos2(rect.right() - 6.0, rect.bottom() - 4.0)));
                continue;
            }
            let color = if *active { c32(self.theme.foreground) } else { c32(self.theme.muted()) };
            let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), font.clone(), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width((text_end - left).max(8.0));
            let galley = ui.fonts(|fonts| fonts.layout_job(job));
            let r = if galley.elided { r.on_hover_text(title.as_str()) } else { r };
            p.galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, color);
            if show_close {
                let spot = Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(18.0, 18.0));
                let c = ui.interact(spot, id.with("close"), Sense::click()).on_hover_text(t("Close tab"));
                if c.hovered() {
                    p.circle_filled(spot.center(), 9.0, c32(self.theme.line()));
                }
                let ink = Stroke::new(1.3_f32, if c.hovered() { c32(self.theme.foreground) } else { c32(self.theme.muted()) });
                let d = 3.2;
                p.line_segment([spot.center() - vec2(d, d), spot.center() + vec2(d, d)], ink);
                p.line_segment([spot.center() + vec2(d, -d), spot.center() + vec2(-d, d)], ink);
                if c.clicked() {
                    todo = Some(TabDo::Close(i));
                    continue;
                }
            }
            if r.clicked() || r.drag_started() {
                todo = Some(TabDo::Select(i));
            }
            if r.double_clicked() {
                todo = Some(TabDo::Rename(i));
            }
            if r.middle_clicked() {
                todo = Some(TabDo::Close(i));
            }
            if r.dragged() && *active {
                if let Some(pos) = ui.input(|input| input.pointer.latest_pos()) {
                    // Swap once the pointer is past the neighbour's middle.
                    if i > 0 && pos.x < centers[i - 1] {
                        todo = Some(TabDo::Move(i - 1));
                    } else if i + 1 < titles.len() && pos.x > rect.right() + width / 2.0 {
                        todo = Some(TabDo::Move(i + 1));
                    }
                }
            }
            r.context_menu(|ui| {
                todo = self.tab_menu(ui, i).or(todo.take());
            });
        }
        let plus = Rect::from_min_size(pos2(x.min(room.right() - PLUS), room.top() + 9.0), vec2(PLUS, room.height() - 12.0));
        let r = ui.interact(plus, ui.id().with("new-tab"), Sense::click()).on_hover_text(format!("{}  Ctrl+Shift+T", t("New tab")));
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t("New tab")));
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(plus, 7.0, c32(self.theme.raised()));
        }
        let ink = Stroke::new(1.5_f32, c32(self.theme.window_text));
        ui.painter().hline(plus.center().x - 5.0..=plus.center().x + 5.0, plus.center().y, ink);
        ui.painter().vline(plus.center().x, plus.center().y - 5.0..=plus.center().y + 5.0, ink);
        if r.clicked() {
            todo = Some(TabDo::New);
        }
        let (cols, rows) = self.size();
        match todo {
            Some(TabDo::Select(i)) => self.app.select_tab(i),
            Some(TabDo::Close(i)) => self.try_close_tab(i),
            Some(TabDo::Move(to)) => self.app.move_tab(to),
            Some(TabDo::New) => self.new_tab(),
            Some(TabDo::Rename(i)) => self.renaming = Some(Renaming::new(i, &titles[i].0)),
            Some(TabDo::Color(i, c)) => self.app.set_tab_color(i, c),
            Some(TabDo::Duplicate(i)) => {
                self.app.select_tab(i);
                self.app.duplicate_tab(cols, rows);
            }
            Some(TabDo::CloseOthers(keep)) => {
                for i in (0..self.app.tab_count()).rev().filter(|i| *i != keep) {
                    // Tabs with something running stay; closing them is a
                    // question of its own.
                    if self.app.running_in_tab(i).is_empty() {
                        self.close_tab(i);
                    }
                }
            }
            None => {}
        }
    }

    pub(crate) fn new_tab(&mut self) {
        let (cols, rows) = self.size();
        if let Err(e) = self.app.new_tab(cols, rows) {
            self.say(f("A new shell could not be started: {}", &[&e.to_string()]));
        }
    }

    fn tab_menu(&self, ui: &mut Ui, i: usize) -> Option<TabDo> {
        let mut todo = None;
        for (name, what) in [("Rename", TabDo::Rename(i)), ("Duplicate", TabDo::Duplicate(i)), ("Close", TabDo::Close(i)), ("Close the others", TabDo::CloseOthers(i))] {
            if ui.button(t(name)).clicked() {
                todo = Some(what);
                ui.close_menu();
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            for color in [None, Some(1u8), Some(3), Some(2), Some(6), Some(4), Some(5)] {
                let (rect, r) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                match color {
                    Some(c) => {
                        ui.painter().rect_filled(rect.shrink(1.0), 4.0, c32(self.theme.ansi[c as usize]));
                    }
                    None => {
                        ui.painter().rect_stroke(rect.shrink(1.5), 4.0, Stroke::new(1.0_f32, c32(self.theme.muted())));
                    }
                }
                if r.on_hover_text(t(if color.is_some() { "Tab colour" } else { "No colour" })).clicked() {
                    todo = Some(TabDo::Color(i, color));
                    ui.close_menu();
                }
            }
        });
        todo
    }

    fn rename_field(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(renaming) = &mut self.renaming else { return };
        let r = ui.put(rect, egui::TextEdit::singleline(&mut renaming.text).margin(vec2(4.0, 2.0)));
        let has_focus = ui.memory(|m| m.has_focus(r.id));
        let id = ui.id().with("rename-started");
        if !ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false)) {
            ui.data_mut(|d| d.insert_temp(id, true));
            r.request_focus();
        } else if r.lost_focus() || !has_focus {
            // Left as it was, the tab goes on following its program.
            if renaming.changed() && !ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.app.rename_tab(renaming.tab, &renaming.text);
            }
            self.renaming = None;
            ui.data_mut(|d| d.remove::<bool>(id));
        }
    }

    fn menu_button(&mut self, ui: &mut Ui, rect: Rect) {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.menu_button(t("Menu"), |ui| {
            ui.set_min_width(230.0);
            let mut chosen = None;
            let mut item = |ui: &mut Ui, id: &'static str, name: &str, key: &str| {
                if ui.add(egui::Button::new(t(name)).shortcut_text(key).frame(false).min_size(vec2(220.0, 26.0))).clicked() {
                    chosen = Some(id);
                }
            };
            item(ui, "new-window", "New window", "Ctrl+Shift+N");
            item(ui, "split-right", "Split to the right", "Ctrl+Shift+D");
            item(ui, "split-down", "Split below", "Ctrl+Shift+E");
            item(ui, "find", "Search", "Ctrl+Shift+F");
            item(ui, "palette", "Do anything by name", "Ctrl+Shift+P");
            ui.separator();
            for page in Page::ALL {
                if page == Page::Keys {
                    ui.separator();
                }
                item(ui, page.id(), page.name(), "");
            }
            ui.separator();
            item(ui, "full-screen", "Full screen", "F11");
            item(ui, "on-top", if self.on_top { "Don't keep on top" } else { "Keep on top" }, "");
            if let Some(id) = chosen {
                ui.close_menu();
                self.act(ui.ctx(), id);
            }
        });
    }

    // ---- Questions ------------------------------------------------------------

    /// Questions stand between the terminal and the bottom line, where the
    /// command that caused them was just typed. The panes above shrink, so
    /// nothing is covered.
    pub(crate) fn question_bar(&mut self, ctx: &egui::Context) {
        if let Some(q) = &self.question {
            let (text, yes) = (q.text.clone(), q.yes);
            let answer = self.ask(ctx, &text, None, &[], yes, None);
            if let Some(a) = answer {
                self.answer(ctx, a);
            }
            return;
        }
        let prompt = self.app.prompt.clone();
        let answer = match &prompt {
            PromptState::Normal => return,
            PromptState::Confirming { pending_line, report_summary, phrase, typed } => {
                let phrase = phrase.as_ref().map(|p| (p.clone(), typed.clone()));
                self.ask(ctx, &t("Run this command?"), Some(pending_line), report_summary, "Run it", phrase)
            }
            PromptState::ConfirmingUnknown => {
                let why = [crate::lang::raw("The line was changed by the shell and can't be read here, so it couldn't be checked.").to_string()];
                self.ask(ctx, &t("Run what's on the line?"), None, &why, "Run it", None)
            }
            PromptState::ConfirmingPaste { text, report_summary } => {
                let first: String = text.chars().take(400).map(|c| if c == '\r' { '\n' } else { c }).collect();
                self.ask(ctx, &t("Paste this?"), Some(&first), report_summary, "Paste", None)
            }
        };
        if let Some(yes) = answer {
            // The same keys a person would press, through the same gate.
            let key = match (&prompt, yes) {
                (PromptState::Confirming { phrase: Some(_), .. }, true) => Key::Enter,
                (_, true) => Key::Char('y'),
                (_, false) => Key::Escape,
            };
            self.app.handle_key(key, Modifiers::none());
        }
    }

    fn ask(&self, ctx: &egui::Context, title: &str, command: Option<&str>, reasons: &[String], yes: &str, phrase: Option<(String, String)>) -> Option<bool> {
        let danger = c32(self.theme.danger());
        let mut answer = None;
        let fill = c32(self.theme.raised());
        egui::TopBottomPanel::bottom("question").frame(egui::Frame::none().fill(fill).inner_margin(egui::Margin::symmetric(18.0, 14.0))).show_separator_line(false).show(ctx, |ui| {
            // One thick line in the warning colour, across the whole edge.
            let edge = ui.max_rect().expand2(vec2(18.0, 14.0));
            ui.painter().hline(edge.x_range(), edge.top() + 1.0, Stroke::new(2.0_f32, if command.is_some() || !reasons.is_empty() { danger } else { c32(self.theme.accent) }));
            down(ui, |ui| {
                ui.label(RichText::new(title).size(15.5));
                if let Some(c) = command {
                    ui.add(egui::Label::new(RichText::new(c).monospace().size(14.0).color(c32(self.theme.foreground))).wrap());
                }
                for r in reasons {
                    // "[high] This ..." in the text front end; here the
                    // line's colour and the words say it.
                    let r = r.split_once("] ").filter(|(level, _)| level.starts_with('[')).map_or(r.as_str(), |(_, rest)| rest).replace('`', "\"");
                    let color = ui.visuals().widgets.noninteractive.fg_stroke.color;
                    ui.add(egui::Label::new(RichText::new(r).size(13.0).color(color)).wrap());
                }
                if let Some((phrase, typed)) = &phrase {
                    across(ui, |ui| {
                        ui.label(f("Type {} and press Enter:", &[phrase]));
                        ui.label(RichText::new(format!("{typed}_")).monospace().size(15.0).color(danger));
                    });
                }
                ui.add_space(2.0);
                across(ui, |ui| {
                    let ready = phrase.as_ref().is_none_or(|(p, typed)| p.eq_ignore_ascii_case(typed));
                    // The safe answer comes first and is the plain one.
                    if ui.button(t("Don't")).on_hover_text("n, Esc").clicked() {
                        answer = Some(false);
                    }
                    let run = egui::Button::new(RichText::new(t(yes)).color(danger)).stroke(Stroke::new(1.0_f32, danger)).fill(Color32::TRANSPARENT);
                    if ui.add_enabled(ready, run).on_hover_text(if phrase.is_some() { "Enter" } else { "y" }).clicked() {
                        answer = Some(true);
                    }
                });
            });
        });
        answer
    }

    // ---- The bottom line --------------------------------------------------------

    pub(crate) fn status_line(&mut self, ctx: &egui::Context, radius: f32) {
        let Some(id) = self.app.active_pane_id() else { return };
        let folder = self.app.active_folder().unwrap_or_default();
        if self.branch.as_ref().map(|(p, _)| p) != Some(&folder) {
            self.branch = Some((folder.clone(), crate::desktop::git_branch(std::path::Path::new(&folder))));
        }
        let context = self.app.context_of(id);
        let last = self.app.tab.active_pane().and_then(|p| p.terminal.blocks.all().iter().rev().find(|b| b.finished_ms.is_some()).cloned());
        let running = self.app.tab.active_pane().and_then(|p| p.terminal.blocks.running().cloned());
        let frame = egui::Frame::none().inner_margin(egui::Margin { left: radius.max(6.0) + 4.0, right: radius.max(6.0) + 4.0, top: 0.0, bottom: 0.0 });
        egui::TopBottomPanel::bottom("status").frame(frame).exact_height(26.0).show_separator_line(false).show(ctx, |ui| {
            let quiet = c32(self.theme.muted());
            let words = |ui: &mut Ui, text: String, color: Color32| ui.label(RichText::new(text).size(12.5).color(color));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if let Some(notice) = self.current_notice() {
                    words(ui, notice.to_string(), c32(self.theme.window_text));
                    return;
                }
                let warn = c32(self.theme.warning());
                if context.is_remote {
                    let host = context.host_label.clone().unwrap_or_default();
                    let color = if context.looks_like_production { c32(self.theme.danger()) } else { warn };
                    words(ui, f("on {}", &[&host]), color);
                } else if !folder.is_empty() {
                    let r = ui.add(egui::Label::new(RichText::new(short_path(&folder)).size(12.5).color(c32(self.theme.window_text))).sense(Sense::click()));
                    if r.on_hover_text(t("Open the folder")).clicked() {
                        crate::desktop::open(&folder);
                    }
                    if let Some(branch) = self.branch.as_ref().and_then(|(_, b)| b.clone()) {
                        words(ui, branch, quiet).on_hover_text(t("Git branch"));
                    }
                }
                if context.privilege == ut_safety::Privilege::Root {
                    words(ui, t("administrator"), c32(self.theme.danger()));
                }
                if context.is_container {
                    words(ui, t("in a container"), warn);
                }
                if self.app.is_private(id) {
                    words(ui, t("private, nothing is kept"), warn);
                }
                if self.app.broadcast {
                    words(ui, t("typing goes to every pane"), warn);
                }
                if let Some(r) = self.app.runner.as_ref().filter(|r| !r.is_finished()) {
                    words(ui, format!("{} {}/{}", r.workflow.name, r.step() + 1, r.workflow.steps.len()), c32(self.theme.accent));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if let Some(b) = running {
                        let s = ut_grid::blocks::now_ms().saturating_sub(b.started_ms.unwrap_or(0)) / 1000;
                        if s >= 2 {
                            words(ui, ut_system::duration(s), quiet);
                        }
                    } else if let Some(b) = last {
                        let ms = b.duration_ms().unwrap_or(0);
                        words(ui, if ms < 10_000 { format!("{:.1} s", ms as f32 / 1000.0) } else { ut_system::duration(ms / 1000) }, quiet).on_hover_text(t("How long the last command took"));
                        if let Some(code) = b.exit.filter(|c| *c != 0) {
                            words(ui, format!("{} {code}", t("failed with")), c32(self.theme.danger()));
                        }
                    }
                });
            });
        });
    }

    // ---- Keys for touch screens ----------------------------------------------------

    pub(crate) fn key_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("keys").frame(egui::Frame::none().inner_margin(egui::Margin::symmetric(8.0, 4.0))).show_separator_line(false).show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                let big = |text: &str| egui::Button::new(RichText::new(text).size(14.0)).min_size(vec2(40.0, 36.0));
                for (name, on) in [("Ctrl", &mut self.keys.ctrl), ("Alt", &mut self.keys.alt)] {
                    if ui.add(big(name).selected(*on)).clicked() {
                        *on = !*on;
                    }
                }
                let keys = [("Esc", Key::Escape), ("Tab", Key::Tab), ("←", Key::Left), ("↓", Key::Down), ("↑", Key::Up), ("→", Key::Right), ("Home", Key::Home), ("End", Key::End)];
                for (name, key) in keys.into_iter().chain(["|", "/", "~", "-", "*", "&", "$"].iter().map(|s| (*s, Key::Char(s.chars().next().unwrap_or(' '))))) {
                    if ui.add(big(name)).clicked() {
                        self.send_key(ctx, key, Modifiers::none());
                    }
                }
            });
        });
    }

    // ---- Side pages -------------------------------------------------------------------

    pub(crate) fn side_page(&mut self, ctx: &egui::Context, radius: f32) {
        let Some(page) = self.sheet else { return };
        let width = (ctx.screen_rect().width() * 0.42).clamp(280.0, 400.0);
        let mut out = Vec::new();
        let mut close = false;
        let frame = egui::Frame::none().inner_margin(egui::Margin { left: 18.0, right: 14.0, top: 10.0, bottom: radius.max(8.0) });
        let content = |ui: &mut Ui, gui: &mut GuiApp, out: &mut Vec<Do>, close: &mut bool| {
            let line = Rect::from_min_max(ui.max_rect().min - vec2(18.0, 10.0), ui.max_rect().max + vec2(14.0, 0.0));
            ui.painter().vline(if is_rtl() { line.right() } else { line.left() }, line.y_range(), Stroke::new(1.0_f32, c32(gui.theme.line())));
            across(ui, |ui| {
                ui.label(RichText::new(t(page.name())).size(18.0));
                let far = if is_rtl() { egui::Layout::left_to_right(egui::Align::Center) } else { egui::Layout::right_to_left(egui::Align::Center) };
                ui.with_layout(far, |ui| {
                    if action(ui, "Close").on_hover_text("Esc").clicked() {
                        *close = true;
                    }
                });
            });
            ui.add_space(4.0);
            // Pages with a list of their own scroll that; the rest scroll whole.
            if matches!(page, Page::History | Page::Packages | Page::Settings) {
                down(ui, |ui| gui.page(ui, page, out));
            } else {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| down(ui, |ui| gui.page(ui, page, out)));
            }
        };
        let panel = if is_rtl() { egui::SidePanel::left("page") } else { egui::SidePanel::right("page") };
        panel.frame(frame).exact_width(width).resizable(false).show_separator_line(false).show(ctx, |ui| content(ui, self, &mut out, &mut close));
        if close {
            self.close_sheet(ctx);
        }
        for d in out {
            self.perform(ctx, d);
        }
    }

    fn page(&mut self, ui: &mut Ui, page: Page, out: &mut Vec<Do>) {
        match page {
            Page::History => {
                let source = match (&self.app.history, self.history_locked) {
                    (Some(s), _) => pages::history::Source::Open(s),
                    (None, true) => pages::history::Source::Locked,
                    (None, false) => pages::history::Source::Off,
                };
                self.pages.history.show(ui, source, self.settings.key_bar, out);
            }
            Page::Workflows => {
                let recent: Vec<String> = self
                    .app
                    .tab
                    .active_pane()
                    .map(|p| {
                        let done: Vec<_> = p.terminal.blocks.all().iter().filter(|b| b.exit == Some(0) && !b.command.is_empty()).map(|b| b.command.trim().to_string()).collect();
                        done[done.len().saturating_sub(5)..].to_vec()
                    })
                    .unwrap_or_default();
                self.pages.workflows.show(ui, &self.files, self.app.runner.as_ref(), &recent, out);
            }
            Page::Ssh => self.pages.ssh.show(ui, out),
            Page::Sessions => self.pages.sessions.show(ui, out),
            Page::Packages => self.pages.packages.show(ui, out),
            Page::System => self.pages.system.show(ui, out),
            Page::Learn => self.pages.learn.show(ui, out),
            Page::Assistant => {
                let app = &self.app;
                let visible = || app.tab.active_pane().map(|p| p.terminal.plain_text().join("\n")).unwrap_or_default();
                self.pages.assistant.show(ui, &self.settings, visible, out);
            }
            Page::Keys => pages::keys::show(ui),
            Page::Settings => self.pages.settings.show(ui, &mut self.settings, &self.themes, out),
        }
    }

    /// Ask before something that can't be undone.
    pub(crate) fn ask_first(&mut self, text: String, yes: &'static str, then: Do) {
        self.question = Some(Question { text, yes, then: After::Do(then) });
    }

    /// The search bar, over the top corner of the panes.
    pub(crate) fn find_bar(&mut self, ctx: &egui::Context) {
        let Some(find) = self.app.find.clone() else { return };
        let at = pos2(self.panes_rect.right() - 12.0, self.panes_rect.top() + 8.0);
        let mut changed = false;
        let mut step = None;
        let mut close = false;
        let mut options = find.options.clone();
        egui::Area::new("find".into()).order(egui::Order::Foreground).pivot(Align2::RIGHT_TOP).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::none().fill(c32(self.theme.raised())).stroke(Stroke::new(1.0_f32, c32(self.theme.line()))).rounding(8.0).inner_margin(8.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.find_text).id(egui::Id::new("find-text")).hint_text(t("Search")).desired_width(190.0).margin(vec2(8.0, 6.0)));
                    if find.query.is_empty() && self.find_text.is_empty() && ui.memory(|m| m.focused().is_none() || m.focused() == Some(super::terminal_id())) {
                        r.request_focus();
                    }
                    changed |= r.changed();
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        // From the newest up, the way output is read back.
                        step = Some(ui.input(|i| i.modifiers.shift));
                        r.request_focus();
                    }
                    let count = match &find.error {
                        Some(_) => t("not a valid pattern"),
                        None if find.query.is_empty() => String::new(),
                        None if find.hits.is_empty() => t("none"),
                        None => format!("{}/{}", find.current + 1, find.hits.len()),
                    };
                    let label = ui.add_sized([56.0, 20.0], egui::Label::new(RichText::new(count).size(12.5)));
                    if let Some(e) = &find.error {
                        label.on_hover_text(e);
                    }
                    changed |= ui.toggle_value(&mut options.case_sensitive, "Aa").on_hover_text(t("Tell capitals apart")).changed();
                    let mut pattern = options.mode == ut_search::Mode::Regex;
                    if ui.toggle_value(&mut pattern, ".*").on_hover_text(t("Regular expression")).changed() {
                        options.mode = if pattern { ut_search::Mode::Regex } else { ut_search::Mode::Literal };
                        changed = true;
                    }
                    if ui.button("↑").on_hover_text("Enter").clicked() {
                        step = Some(false);
                    }
                    if ui.button("↓").on_hover_text("Shift+Enter").clicked() {
                        step = Some(true);
                    }
                    close = action(ui, "Close").clicked();
                });
            });
        });
        if changed {
            if let Some(f) = &mut self.app.find {
                f.query = self.find_text.clone();
                f.options = options;
            }
            self.app.run_find();
        }
        if let Some(forward) = step {
            self.app.find_step(forward);
        }
        if close {
            self.close_find(ctx);
        }
    }

    pub(crate) fn close_find(&mut self, ctx: &egui::Context) {
        self.app.find = None;
        ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
    }

    /// How bright a flash for the bell still is.
    pub(crate) fn flash_strength(&self) -> f32 {
        let Some(at) = self.flash else { return 0.0 };
        1.0 - (at.elapsed().as_secs_f32() / Duration::from_millis(180).as_secs_f32()).min(1.0)
    }
}
