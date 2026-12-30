//! The panes: their cells, borders, scroll bars, command marks, and the
//! mouse over them.

use super::GuiApp;
use crate::desktop;
use crate::export::Format;
use crate::lang::{f, t};
use crate::look::c32;
use crate::paint::{self, Look};
use egui::{pos2, vec2, Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::path::Path;
use ut_grid::MouseMode;
use ut_input::{Modifiers, MouseButton};
use ut_links::Target;
use ut_tui::{MouseInput, MouseKind};
use ut_ui::{Direction, Rect as URect};

/// How close (in points) the pointer must be to a border to grab it.
const DIVIDER_GRAB: f32 = 4.0;
/// Room left of the text, where each command's mark is.
const GUTTER: f32 = 14.0;
const PAD: Vec2 = vec2(6.0, 6.0);

#[derive(Default)]
pub(crate) struct Mouse {
    /// The pane a press started in (drags keep selecting there).
    pane: Option<u64>,
    /// When and where the last left click was, and how many in a row.
    last_click: Option<(f64, Pos2, u8)>,
    /// Trackpads scroll in points; collected until a wheel notch is full.
    wheel: f32,
    /// What the open right-click menu is about.
    menu: Option<Menu>,
    /// "Paste" was chosen in the menu; the text comes as an event.
    pub pasting: bool,
    /// The pane whose scroll bar is being dragged.
    scrolling: Option<u64>,
}

#[derive(Clone)]
struct Menu {
    pane: u64,
    link: Option<Target>,
    block: Option<u32>,
}

fn mods(ctx: &egui::Context) -> Modifiers {
    ctx.input(|i| Modifiers { ctrl: i.modifiers.ctrl, alt: i.modifiers.alt, shift: i.modifiers.shift })
}

impl GuiApp {
    fn bounds(&self) -> URect {
        URect { x: 0.0, y: 0.0, w: self.panes_rect.width(), h: self.panes_rect.height() }
    }

    /// The cell at `pos` in a pane (the row can be outside while dragging).
    fn cell_at(&self, pane: u64, pos: Pos2) -> Option<(usize, isize)> {
        let rect = self.pane_text.get(&pane)?;
        let cell = self.cell.max(Vec2::splat(1.0));
        Some((((pos.x - rect.min.x) / cell.x).floor().max(0.0) as usize, ((pos.y - rect.min.y) / cell.y).floor() as isize))
    }

    fn pane_under(&self, pos: Pos2) -> Option<u64> {
        let local = pos - self.panes_rect.min;
        let rects = self.app.layout.effective_layout().rects(self.bounds());
        rects.into_iter().find(|(_, r)| local.x >= r.x && local.x < r.x + r.w && local.y >= r.y && local.y < r.y + r.h).map(|(id, _)| id)
    }

    /// The link under a cell: what it is, its row and columns.
    fn link_at(&self, pane: u64, pos: Pos2) -> Option<(Target, usize, usize, usize)> {
        let (col, row) = self.cell_at(pane, pos)?;
        let terminal = self.app.grid_for(pane)?;
        let row = usize::try_from(row).ok().filter(|r| *r < terminal.rows())?;
        // A link the program itself put on these words.
        let cells = terminal.view_row(row);
        if let Some(address) = cells.get(col).and_then(|c| terminal.link(c.style.link)) {
            let mut target = ut_links::hidden(address)?;
            if let Target::Path { path, .. } = &mut target {
                *path = ut_links::resolve(path, None, None)?.to_string_lossy().into_owned();
            }
            let same = |c: &&ut_grid::Cell| c.style.link == cells[col].style.link;
            let from = col - cells[..col].iter().rev().take_while(same).count();
            let to = col + cells[col..].iter().take_while(same).count();
            return Some((target, row, from, to));
        }
        // Characters and columns differ once there is a wide one.
        let mut text = String::new();
        let mut columns = Vec::new();
        for (c, cell) in terminal.view_row(row).iter().enumerate().filter(|(_, c)| c.width != 0) {
            for ch in cell.text.chars() {
                text.push(ch);
                columns.push(c);
            }
        }
        let link = ut_links::find(&text).into_iter().find(|l| columns.get(l.start).is_some_and(|a| *a <= col) && columns.get(l.end - 1).is_some_and(|b| col <= *b))?;
        // A word that looks like a path is one only if it's there.
        if let Target::Path { path, .. } = &link.target {
            ut_links::resolve(path, self.app.folder_of(pane).as_deref().map(Path::new), Some(&desktop::home()))?;
        }
        Some((link.target, row, columns[link.start], columns[link.end - 1] + 1))
    }

    fn open_link(&mut self, pane: u64, target: &Target) {
        let opened = match target {
            Target::Url(u) => desktop::open(u),
            Target::Email(e) => desktop::open(&format!("mailto:{e}")),
            Target::Ip(ip) => desktop::open(&if ip.contains(':') && !ip.contains('.') { format!("http://[{ip}]") } else { format!("http://{ip}") }),
            Target::Path { path, .. } => {
                let folder = self.app.folder_of(pane);
                ut_links::resolve(path, folder.as_deref().map(Path::new), Some(&desktop::home())).is_some_and(|p| desktop::open(&p.to_string_lossy()))
            }
        };
        if !opened {
            self.say(t("It could not be opened."));
        }
    }

    pub(crate) fn pointer(&mut self, ctx: &egui::Context, event: &egui::Event, now: f64) {
        // Something lies over the panes: a menu, the search bar, the list.
        let covered = self.palette.is_open || ctx.input(|i| i.pointer.latest_pos()).and_then(|p| ctx.layer_id_at(p)).is_some_and(|l| l.order > egui::Order::Middle);
        match event {
            egui::Event::PointerButton { pos, button, pressed, .. } => {
                let button = match button {
                    egui::PointerButton::Primary => MouseButton::Left,
                    egui::PointerButton::Secondary => MouseButton::Right,
                    egui::PointerButton::Middle => MouseButton::Middle,
                    _ => return,
                };
                if !pressed {
                    self.release(*pos, button, mods(ctx));
                } else if !covered && self.panes_rect.contains(*pos) {
                    self.press(ctx, *pos, button, now);
                }
            }
            egui::Event::PointerMoved(pos) => {
                if self.app.dragging_divider() {
                    let local = *pos - self.panes_rect.min;
                    self.app.drag_divider(local.x, local.y);
                    return;
                }
                if let Some(pane) = self.mouse.scrolling {
                    self.drag_scroll_bar(pane, pos.y);
                    return;
                }
                let held = ctx.input(|i| {
                    let p = &i.pointer;
                    [(p.primary_down(), MouseButton::Left), (p.secondary_down(), MouseButton::Right), (p.middle_down(), MouseButton::Middle)].into_iter().find(|(d, _)| *d).map(|(_, b)| b)
                });
                let (pane, kind) = match (self.mouse.pane, held) {
                    (Some(pane), Some(b)) => (pane, MouseKind::Drag(b)),
                    _ if covered => return,
                    _ => match self.pane_under(*pos).filter(|_| self.panes_rect.contains(*pos)) {
                        Some(pane) => (pane, MouseKind::Move),
                        None => return,
                    },
                };
                self.mouse_to(pane, *pos, kind, mods(ctx), 1);
            }
            egui::Event::MouseWheel { unit, delta, modifiers } => {
                let Some(pos) = ctx.input(|i| i.pointer.latest_pos()).filter(|p| !covered && self.panes_rect.contains(*p)) else { return };
                let Some(pane) = self.pane_under(pos) else { return };
                self.mouse.wheel += match unit {
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * 3.0,
                    egui::MouseWheelUnit::Point => delta.y / (self.cell.y.max(1.0) * ut_tui::WHEEL_LINES as f32),
                };
                while self.mouse.wheel.abs() >= 1.0 {
                    let up = self.mouse.wheel > 0.0;
                    self.mouse.wheel -= self.mouse.wheel.signum();
                    if modifiers.ctrl {
                        self.text_size(if up { 1.0 } else { -1.0 });
                    } else {
                        self.mouse_to(pane, pos, if up { MouseKind::WheelUp } else { MouseKind::WheelDown }, mods(ctx), 1);
                    }
                }
            }
            _ => {}
        }
    }

    fn mouse_to(&mut self, pane: u64, pos: Pos2, kind: MouseKind, mods: Modifiers, clicks: u8) -> Option<String> {
        let (col, row) = self.cell_at(pane, pos)?;
        self.app.handle_mouse(MouseInput { pane, col, row, kind, mods, clicks })
    }

    fn press(&mut self, ctx: &egui::Context, pos: Pos2, button: MouseButton, now: f64) {
        let local = pos - self.panes_rect.min;
        if button == MouseButton::Left && self.app.start_divider_drag(self.bounds(), local.x, local.y, DIVIDER_GRAB) {
            return;
        }
        let Some(pane) = self.pane_under(pos) else { return };
        self.app.focus_pane(pane);
        ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
        let Some(text) = self.pane_text.get(&pane).copied() else { return };
        if pos.x < text.left() - 2.0 {
            return; // the marks beside the text take their own clicks
        }
        if button == MouseButton::Left && pos.x > text.right() {
            self.mouse.scrolling = Some(pane);
            self.drag_scroll_bar(pane, pos.y);
            return;
        }
        let m = mods(ctx);
        let reports = self.app.grid_for(pane).is_some_and(|x| x.mouse_reporting != MouseMode::Off) && !m.shift;
        self.mouse.menu = None;
        if button == MouseButton::Right && !reports {
            let block = self.cell_at(pane, pos).and_then(|(_, row)| {
                let terminal = self.app.grid_for(pane)?;
                let info = terminal.view_row_info(usize::try_from(row).ok()?.min(terminal.rows().saturating_sub(1)));
                Some(info.output.max(info.prompt)).filter(|b| *b > 0)
            });
            self.mouse.menu = Some(Menu { pane, link: self.link_at(pane, pos).map(|l| l.0), block });
            return;
        }
        if button == MouseButton::Left && m.ctrl {
            if let Some((target, ..)) = self.link_at(pane, pos) {
                self.open_link(pane, &target);
                return;
            }
        }
        // The middle button pastes the selection, as everywhere on Linux.
        if button == MouseButton::Middle && !reports {
            if let Some(text) = ut_system::read(if std::env::var_os("WAYLAND_DISPLAY").is_some() { "wl-paste" } else { "xclip" }, if std::env::var_os("WAYLAND_DISPLAY").is_some() { &["-p", "-n"] } else { &["-o", "-selection", "primary"] }) {
                self.app.paste(&text);
            }
            return;
        }
        let mut clicks = 1;
        if button == MouseButton::Left {
            if let Some((at, last, n)) = self.mouse.last_click {
                if now - at < 0.4 && last.distance(pos) < 4.0 {
                    clicks = (n % 3) + 1;
                }
            }
            self.mouse.last_click = Some((now, pos, clicks));
        }
        self.mouse.pane = Some(pane);
        self.mouse_to(pane, pos, MouseKind::Press(button), m, clicks);
    }

    fn release(&mut self, pos: Pos2, button: MouseButton, m: Modifiers) {
        self.mouse.scrolling = None;
        if self.app.dragging_divider() {
            self.app.end_divider_drag();
            return;
        }
        if let Some(pane) = self.mouse.pane.take() {
            if let Some(text) = self.mouse_to(pane, pos, MouseKind::Release(button), m, 1) {
                desktop::set_selection(text);
            }
        }
    }

    fn drag_scroll_bar(&mut self, pane: u64, y: f32) {
        let Some(rect) = self.pane_text.get(&pane).copied() else { return };
        let Some(terminal) = self.app.grid_for_mut(pane) else { return };
        let total = (terminal.scrollback_len() + terminal.rows()) as f32;
        let middle = ((y - rect.top()) / rect.height()).clamp(0.0, 1.0) * total;
        let top = (middle - terminal.rows() as f32 / 2.0).max(0.0) as isize;
        let wanted = terminal.scrollback_len() as isize - top;
        terminal.scroll_view(wanted - terminal.view_offset() as isize);
    }

    // ---- Drawing --------------------------------------------------------------

    pub(crate) fn central(&mut self, ctx: &egui::Context) {
        let solid = self.settings.opacity;
        let ground = c32(self.theme.background);
        let fill = if solid < 1.0 { ground.gamma_multiply(solid) } else { ground };
        // Without the bottom line the panes reach the window's round corners.
        let bare = !self.settings.status_bar && !self.settings.key_bar;
        let round = ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false));
        let r = if bare && !round { crate::frame::RADIUS } else { 0.0 };
        let frame = egui::Frame::none().fill(fill).rounding(egui::Rounding { nw: 0.0, ne: 0.0, sw: r, se: r });
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| self.draw_panes(ui));
        self.find_bar(ctx);
    }

    fn draw_panes(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        self.panes_rect = area;
        let ctx = ui.ctx().clone();
        let id = super::terminal_id();
        let response = ui.interact(area, id, Sense::click());
        // What a screen reader says: the last lines, with the cursor's.
        response.widget_info(|| {
            let text = self.app.tab.active_pane().map(|p| p.terminal.plain_text()).unwrap_or_default();
            let last: Vec<&str> = text.iter().map(|l| l.trim_end()).filter(|l| !l.is_empty()).collect();
            egui::WidgetInfo::labeled(egui::WidgetType::Other, true, last[last.len().saturating_sub(12)..].join("\n"))
        });
        // The shell gets Tab, the arrows and Esc; egui would move between
        // buttons with them.
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
            if m.focused().is_none() {
                m.request_focus(id);
            }
        });
        let has_keyboard = ctx.memory(|m| m.focused() == Some(id)) && !self.palette.is_open && (ctx.input(|i| i.focused) || self.demo.is_running());
        self.pointer_shape(&ctx, area);

        if self.mouse.menu.is_some() {
            response.context_menu(|ui| self.menu(ui));
        }

        let active = self.app.active_pane_id();
        let layout = self.app.layout.effective_layout();
        let rects = layout.rects(self.bounds());
        let several = rects.len() > 1;
        let blink_on = self.settings.reduced_motion || self.demo.is_running() || (ui.input(|i| i.time) / 0.53) as i64 % 2 == 0;
        self.pane_text.clear();
        // Scrolled out of view for a while: the card's memory is given back.
        let now = ui.input(|i| i.time);
        self.textures.retain(|_, (_, seen)| now - *seen < 20.0);
        let ppp = ctx.pixels_per_point();
        let pixels = ((self.cell.x * ppp).round() as u16, (self.cell.y * ppp).round() as u16);
        self.app.set_cell_pixels(pixels);
        for (pane, r) in &rects {
            let outer = Rect::from_min_size(area.min + vec2(r.x, r.y), vec2(r.w, r.h));
            let mut inner = Rect::from_min_max(outer.min + vec2(GUTTER, PAD.y), outer.max - vec2(PAD.x + 6.0, PAD.y));
            let cols = (inner.width() / self.cell.x.max(1.0)).floor().max(4.0) as u16;
            let rows = (inner.height() / self.cell.y.max(1.0)).floor().max(2.0) as u16;
            inner.set_width(f32::from(cols) * self.cell.x);
            inner.set_height(f32::from(rows) * self.cell.y);
            self.pane_text.insert(*pane, inner);
            if self.cell != Vec2::ZERO && self.sizes.get(pane) != Some(&(cols, rows)) {
                if let Some(p) = self.app.tab.panes_mut().iter_mut().find(|p| p.id == *pane) {
                    let _ = p.resize(cols, rows);
                }
                self.sizes.insert(*pane, (cols, rows));
            }
            let focused = Some(*pane) == active;
            self.draw_pane(ui, *pane, outer, inner, focused, focused && has_keyboard, several, blink_on);
        }
        for d in layout.dividers(self.bounds()) {
            let (a, b) = match d.direction {
                Direction::Horizontal => (pos2(d.at, d.container.y), pos2(d.at, d.container.y + d.container.h)),
                Direction::Vertical => (pos2(d.container.x, d.at), pos2(d.container.x + d.container.w, d.at)),
            };
            ui.painter().line_segment([area.min + a.to_vec2(), area.min + b.to_vec2()], Stroke::new(1.0_f32, c32(self.theme.line())));
        }
        let flash = self.flash_strength();
        if flash > 0.0 {
            ui.painter().rect_filled(area, 0.0, c32(self.theme.foreground).gamma_multiply(flash * 0.12));
            ctx.request_repaint();
        }
    }

    fn pointer_shape(&self, ctx: &egui::Context, area: Rect) {
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p)) else { return };
        if self.palette.is_open || ctx.layer_id_at(pos).is_some_and(|l| l.order > egui::Order::Middle) {
            return;
        }
        let local = pos - area.min;
        let over = self.app.layout.effective_layout().dividers(self.bounds()).into_iter().find(|d| match d.direction {
            Direction::Horizontal => (local.x - d.at).abs() <= DIVIDER_GRAB && local.y >= d.container.y && local.y <= d.container.y + d.container.h,
            Direction::Vertical => (local.y - d.at).abs() <= DIVIDER_GRAB && local.x >= d.container.x && local.x <= d.container.x + d.container.w,
        });
        let link = ctx.input(|i| i.modifiers.ctrl) && self.pane_under(pos).and_then(|p| self.link_at(p, pos)).is_some();
        // Words can name one address and lead to another: show where.
        if link {
            if let Some(address) = self.pane_under(pos).and_then(|p| {
                let (col, row) = self.cell_at(p, pos)?;
                let terminal = self.app.grid_for(p)?;
                let row = usize::try_from(row).ok().filter(|r| *r < terminal.rows())?;
                terminal.link(terminal.view_row(row).get(col)?.style.link).map(str::to_string)
            }) {
                egui::show_tooltip_at_pointer(ctx, egui::LayerId::background(), egui::Id::new("link-address"), |ui| ui.label(address));
            }
        }
        let on_text = self.pane_text.values().any(|r| r.contains(pos));
        ctx.set_cursor_icon(match over.map(|d| d.direction) {
            Some(Direction::Horizontal) => egui::CursorIcon::ResizeHorizontal,
            Some(Direction::Vertical) => egui::CursorIcon::ResizeVertical,
            None if link => egui::CursorIcon::PointingHand,
            None if on_text => egui::CursorIcon::Text,
            None => return,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pane(&mut self, ui: &mut Ui, pane: u64, outer: Rect, inner: Rect, active: bool, has_keyboard: bool, several: bool, blink_on: bool) {
        let ctx = ui.ctx().clone();
        let ctrl = ctx.input(|i| i.modifiers.ctrl);
        let hover = ctx.input(|i| i.pointer.hover_pos()).filter(|p| inner.contains(*p));
        let link = hover.filter(|_| ctrl).and_then(|p| self.link_at(pane, p)).map(|(_, row, a, b)| (row, a, b));
        let Some(terminal) = self.app.grid_for(pane) else { return };
        let painter = ui.painter().with_clip_rect(outer);
        let look = Look {
            theme: &self.theme,
            font: self.font(),
            cell: self.cell,
            focused: has_keyboard,
            blink_on,
            reorder: self.settings.right_to_left,
            find: self.app.find.as_ref().filter(|_| active),
            link,
        };
        paint::terminal(&painter, inner.min, terminal, &look);
        paint::pictures(&painter, inner.min, terminal, self.cell, &mut self.textures);
        // Which pane has the keyboard, only when there's a choice.
        if several && active {
            painter.hline(outer.x_range(), outer.top() + 1.0, Stroke::new(2.0_f32, c32(self.theme.accent)));
        }

        // What an input method is still putting together, at the cursor.
        if let Some((col, row)) = terminal.view_cursor().filter(|_| active) {
            let at = inner.min + vec2(col as f32 * self.cell.x, row as f32 * self.cell.y);
            let spot = Rect::from_min_size(at, self.cell);
            if has_keyboard {
                ctx.output_mut(|o| o.ime = Some(egui::output::IMEOutput { rect: inner, cursor_rect: spot }));
            }
            if !self.keys.composing.is_empty() {
                let text = ut_bidi::display(&self.keys.composing, false);
                let galley = painter.layout_no_wrap(text, self.font(), c32(self.theme.foreground));
                let r = Rect::from_min_size(at, galley.size());
                painter.rect_filled(r, 0.0, c32(self.theme.raised()));
                painter.galley(at, galley, Color32::WHITE);
                painter.hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, c32(self.theme.accent)));
            }
        }

        // The scroll bar, once there's something above.
        let (back, offset, rows) = (terminal.scrollback_len(), terminal.view_offset(), terminal.rows());
        if back > 0 {
            let track = Rect::from_min_max(pos2(outer.right() - 7.0, inner.top()), pos2(outer.right() - 3.0, outer.bottom() - PAD.y));
            let total = (back + rows) as f32;
            let height = (track.height() * rows as f32 / total).max(24.0);
            let top = track.top() + (track.height() - height) * (back - offset) as f32 / back as f32;
            let near = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| outer.contains(p) && p.x > inner.right());
            let strength = if near || self.mouse.scrolling == Some(pane) { 0.8 } else if offset > 0 { 0.55 } else { 0.3 };
            painter.rect_filled(Rect::from_min_size(pos2(track.left(), top), vec2(4.0, height)), 2.0, c32(self.theme.muted()).gamma_multiply(strength));
        }

        // A mark beside each prompt: how its command ended.
        let marks: Vec<(usize, u32, Color32)> = (0..rows)
            .filter_map(|row| {
                let id = terminal.view_row_info(row).prompt;
                let block = terminal.blocks.get(id).filter(|b| id > 0 && b.started_ms.is_some())?;
                let color = if block.is_running() { self.theme.accent } else if block.failed() { self.theme.danger() } else { self.theme.muted() };
                Some((row, id, c32(color)))
            })
            .collect();
        let ended = self.app.ended(pane).cloned();
        for (row, block, color) in marks {
            let middle = pos2(outer.left() + GUTTER / 2.0, inner.top() + (row as f32 + 0.5) * self.cell.y);
            let spot = Rect::from_center_size(middle, vec2(GUTTER, self.cell.y));
            let r = ui.interact(spot, ui.id().with(("mark", pane, block)), Sense::click());
            let h = self.cell.y * if r.hovered() { 0.4 } else { 0.28 };
            ui.painter().vline(middle.x, middle.y - h..=middle.y + h, Stroke::new(if r.hovered() { 3.0_f32 } else { 2.0 }, color));
            let popup = ui.id().with(("block-menu", pane, block));
            if r.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(210.0);
                self.app.focus_pane(pane);
                self.block_items(ui, pane, block);
            });
        }
        if offset > 0 && self.app.find.is_none() {
            let words = f("{} lines up. Back to the end", &[&offset.to_string()]);
            let galley = ui.painter().layout_no_wrap(words, egui::FontId::proportional(12.5), c32(self.theme.window_text));
            let size = galley.size() + vec2(20.0, 10.0);
            let rect = Rect::from_min_size(outer.right_bottom() - size - vec2(16.0, 10.0), size);
            let r = ui.interact(rect, ui.id().with(("to-end", pane)), Sense::click());
            ui.painter().rect(rect, 6.0, c32(self.theme.raised()), Stroke::new(1.0_f32, c32(self.theme.line())));
            ui.painter().galley(rect.min + vec2(10.0, 5.0), galley, Color32::WHITE);
            if r.clicked() {
                if let Some(terminal) = self.app.grid_for_mut(pane) {
                    terminal.scroll_view_to_bottom();
                }
            }
        }
        if let Some(e) = ended {
            let rect = Rect::from_min_max(pos2(outer.left(), outer.bottom() - 30.0), outer.max);
            ui.painter().rect_filled(rect, 0.0, c32(self.theme.raised()));
            let how = e.code.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
            ui.painter().text(rect.left_center() + vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, f("It ended with code {}. Enter starts it again, Esc closes it.", &[&how]), egui::FontId::proportional(13.0), c32(self.theme.window_text));
        }
    }

    // ---- The right-click menu ---------------------------------------------------

    fn menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(220.0);
        let Some(menu) = self.mouse.menu.clone() else { return };
        let ctx = ui.ctx().clone();
        let item = |ui: &mut Ui, name: &str, key: &str, enabled: bool| {
            let clicked = ui.add_enabled(enabled, egui::Button::new(t(name)).shortcut_text(key).frame(false).min_size(vec2(210.0, 25.0))).clicked();
            if clicked {
                ui.close_menu();
            }
            clicked
        };
        if let Some(target) = &menu.link {
            let words = match target {
                Target::Url(u) => u.clone(),
                Target::Path { path, .. } => path.clone(),
                Target::Email(e) => e.clone(),
                Target::Ip(i) => i.clone(),
            };
            crate::widgets::detail(ui, &words);
            if item(ui, "Open", "Ctrl+click", true) {
                self.open_link(menu.pane, target);
            }
            if item(ui, "Copy the link", "", true) {
                self.copy(&ctx, words);
            }
            if let Target::Path { path, line, .. } = target {
                if item(ui, "Edit in the terminal", "", true) {
                    let editor = std::env::var("EDITOR").ok().filter(|e| ut_plugin_ssh::is_safe_word(e)).unwrap_or_else(|| "nano".into());
                    let at = line.map(|l| format!("+{l} ")).unwrap_or_default();
                    self.perform(&ctx, crate::pages::Do::Type(format!("{editor} {at}{}", ut_links::shell_quote(path))));
                }
            }
            ui.separator();
        }
        let selected = self.app.selection_text().is_some();
        if item(ui, "Copy", "Ctrl+Shift+C", selected) {
            self.act(&ctx, "copy");
        }
        if item(ui, "Paste", "Ctrl+Shift+V", true) {
            // Arrives as a paste event, through the same check.
            self.mouse.pasting = true;
            ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        if let Some(block) = menu.block {
            ui.separator();
            self.block_items(ui, menu.pane, block);
        }
        ui.separator();
        for (name, key, id) in [
            ("Search", "Ctrl+Shift+F", "find"),
            ("Split to the right", "Ctrl+Shift+D", "split-right"),
            ("Split below", "Ctrl+Shift+E", "split-down"),
            ("Close this pane", "Ctrl+Shift+Q", "close-pane"),
        ] {
            if item(ui, name, key, true) {
                self.act(&ctx, id);
            }
        }
    }

    /// What can be done with one command and its output.
    fn block_items(&mut self, ui: &mut Ui, pane: u64, block: u32) {
        let Some(command) = self.app.grid_for(pane).and_then(|x| x.blocks.get(block)).map(|b| b.command.clone()) else { return };
        if command.trim().is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        crate::widgets::detail(ui, &command);
        let item = |ui: &mut Ui, name: &str| {
            let clicked = ui.add(egui::Button::new(t(name)).frame(false).min_size(vec2(200.0, 25.0))).clicked();
            if clicked {
                ui.close_menu();
            }
            clicked
        };
        if item(ui, "Copy the output") {
            if let Some(text) = self.app.output_of(pane, block) {
                self.copy(&ctx, text);
            }
        }
        if item(ui, "Copy the command") {
            self.copy(&ctx, command.clone());
        }
        if item(ui, "Type it again") {
            self.perform(&ctx, crate::pages::Do::Type(command.trim().to_string()));
        }
        if item(ui, "What does it do?") {
            self.pages.learn.explain(command.trim());
            self.open_page(crate::pages::Page::Learn);
        }
        if item(ui, "Save the output as text") {
            self.save_output(Some(block), Format::Text);
        }
        if item(ui, "Save the output as Markdown") {
            self.save_output(Some(block), Format::Markdown);
        }
        if item(ui, "Save the output as a web page") {
            self.save_output(Some(block), Format::Html);
        }
    }
}
