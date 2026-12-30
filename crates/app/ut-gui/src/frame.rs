//! The window's own frame: Zohara's round window buttons, moving and
//! resizing.
//!
//! The buttons copy Zohara's window decoration
//! (`zohara-settings/data/kwin/decorations/kwin4_decoration_qml_zohara`,
//! `ZoharaButton.qml`) measure for measure: 24-point circles 8 points
//! apart, a dash, a square and a cross drawn with a 1.7-point round line,
//! the text colour as a faint veil behind them, and red only for Close
//! while the pointer is on it. That decoration is off by default for other
//! apps, so this window draws the buttons itself and always has them. They
//! sit on the side picked in Zohara Settings (see `ut_theme::desktop`).

use crate::look::c32;
use egui::{pos2, vec2, Color32, CursorIcon, Pos2, Rect, ResizeDirection, Sense, Stroke, Ui, ViewportCommand};
use ut_theme::desktop::{button_order, ButtonSide, WindowButton};
use ut_theme::Theme;

pub const TITLE_HEIGHT: f32 = 40.0;
pub const RADIUS: f32 = 10.0;
const BUTTON: f32 = 24.0;
const GAP: f32 = 8.0;
const MARGIN: f32 = 8.0;
/// How far from the window's edge a resize can be grabbed.
const EDGE: f32 = 5.0;

/// The width the three buttons take, margins included.
pub const BUTTONS_WIDTH: f32 = MARGIN * 2.0 + BUTTON * 3.0 + GAP * 2.0;

fn label(button: WindowButton, maximized: bool) -> &'static str {
    match (button, maximized) {
        (WindowButton::Minimize, _) => "Minimize",
        (WindowButton::Maximize, false) => "Maximize",
        (WindowButton::Maximize, true) => "Restore",
        (WindowButton::Close, _) => "Close",
    }
}

/// The lines of a button's symbol, relative to the button's middle, with
/// `h` half the symbol's size. The same shapes as `ZoharaButton.qml`.
fn symbol(button: WindowButton, maximized: bool, h: f32) -> Vec<Vec<Pos2>> {
    match (button, maximized) {
        (WindowButton::Minimize, _) => vec![vec![pos2(-h, h * 0.7), pos2(h, h * 0.7)]],
        (WindowButton::Maximize, false) => vec![vec![pos2(-h, -h), pos2(h, -h), pos2(h, h), pos2(-h, h), pos2(-h, -h)]],
        (WindowButton::Maximize, true) => {
            let (l, t, s) = (-h, -h * 0.5, h * 1.5);
            vec![
                vec![pos2(l, t), pos2(l + s, t), pos2(l + s, t + s), pos2(l, t + s), pos2(l, t)],
                vec![pos2(-h * 0.5, -h * 0.5), pos2(-h * 0.5, -h), pos2(h, -h), pos2(h, h * 0.5), pos2(h * 0.5, h * 0.5)],
            ]
        }
        (WindowButton::Close, _) => vec![vec![pos2(-h, -h), pos2(h, h)], vec![pos2(h, -h), pos2(-h, h)]],
    }
}

/// Draw the buttons at their side of `bar` and act on a click.
pub fn window_buttons(ui: &mut Ui, bar: Rect, side: ButtonSide, theme: &Theme, close: &mut bool) {
    let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    let mut x = match side {
        ButtonSide::Left => bar.left() + MARGIN,
        ButtonSide::Right => bar.right() - BUTTONS_WIDTH + MARGIN,
    };
    let base = if theme.is_dark() { Color32::WHITE } else { Color32::BLACK };
    for button in button_order(side) {
        let rect = Rect::from_min_size(pos2(x, bar.center().y - BUTTON / 2.0), vec2(BUTTON, BUTTON));
        x += BUTTON + GAP;
        let name = label(button, maximized);
        let response = ui.interact(rect, ui.id().with(("window-button", name)), Sense::click()).on_hover_text(name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        let pressed = response.is_pointer_button_down_on();
        let hot = response.hovered() || pressed;
        let warns = button == WindowButton::Close && hot;
        let circle = match (warns, pressed, hot) {
            (true, true, _) => Color32::from_rgb(0xc2, 0x3b, 0x3f),
            (true, false, _) => Color32::from_rgb(0xe5, 0x48, 0x4d),
            (false, true, _) => base.gamma_multiply(0.28),
            (false, false, true) => base.gamma_multiply(0.20),
            _ => base.gamma_multiply(0.10),
        };
        let painter = ui.painter();
        painter.circle_filled(rect.center(), BUTTON / 2.0, circle);
        if response.has_focus() {
            painter.circle_stroke(rect.center(), BUTTON / 2.0 + 2.0, Stroke::new(1.5_f32, c32(theme.accent)));
        }
        let ink = if warns { Color32::WHITE } else { c32(theme.window_text) };
        for path in symbol(button, maximized, BUTTON * 0.21) {
            let points: Vec<Pos2> = path.iter().map(|p| rect.center() + p.to_vec2()).collect();
            // Round ends and corners, which epaint's lines don't have.
            for p in &points {
                painter.circle_filled(*p, 0.85, ink);
            }
            painter.add(egui::Shape::line(points, Stroke::new(1.7_f32, ink)));
        }
        if response.clicked() {
            match button {
                WindowButton::Minimize => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                WindowButton::Maximize => ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                WindowButton::Close => *close = true,
            }
        }
    }
}

/// Moving the window by an empty part of the title bar; a double click
/// maximizes or restores it.
pub fn drag_area(ui: &Ui, rect: Rect) {
    let response = ui.interact(rect, ui.id().with("window-drag"), Sense::click_and_drag());
    if response.double_clicked() {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Which edge or corner of `window` is under `pos`.
pub fn edge_at(window: Rect, pos: Pos2) -> Option<ResizeDirection> {
    if !window.contains(pos) {
        return None;
    }
    // Corners are easier to hit than their two edges alone.
    let near = |d: f32, reach: f32| d <= reach;
    let (l, r) = (pos.x - window.left(), window.right() - pos.x);
    let (t, b) = (pos.y - window.top(), window.bottom() - pos.y);
    let corner = EDGE * 2.5;
    let on_edge = near(l, EDGE) || near(r, EDGE) || near(t, EDGE) || near(b, EDGE);
    if !on_edge {
        return None;
    }
    Some(match (near(l, corner), near(r, corner), near(t, corner), near(b, corner)) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        _ if near(l, EDGE) => ResizeDirection::West,
        _ if near(r, EDGE) => ResizeDirection::East,
        _ if near(t, EDGE) => ResizeDirection::North,
        _ => ResizeDirection::South,
    })
}

/// Resize by dragging the window's edges. Returns true while the pointer
/// is on one, so the click isn't also given to what's underneath.
pub fn resize_edges(ctx: &egui::Context) -> bool {
    let (pos, pressed, fixed) = ctx.input(|i| {
        let v = i.viewport();
        (i.pointer.latest_pos(), i.pointer.primary_pressed(), v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false))
    });
    if fixed {
        return false;
    }
    let Some(direction) = pos.and_then(|p| edge_at(ctx.screen_rect(), p)) else { return false };
    ctx.set_cursor_icon(match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners_are_told_apart() {
        let w = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        assert_eq!(edge_at(w, pos2(1.0, 150.0)), Some(ResizeDirection::West));
        assert_eq!(edge_at(w, pos2(399.0, 150.0)), Some(ResizeDirection::East));
        assert_eq!(edge_at(w, pos2(200.0, 1.0)), Some(ResizeDirection::North));
        assert_eq!(edge_at(w, pos2(200.0, 299.0)), Some(ResizeDirection::South));
        assert_eq!(edge_at(w, pos2(2.0, 9.0)), Some(ResizeDirection::NorthWest));
        assert_eq!(edge_at(w, pos2(398.0, 298.0)), Some(ResizeDirection::SouthEast));
        assert_eq!(edge_at(w, pos2(200.0, 150.0)), None);
    }

    /// The symbols are Zohara's: one dash, one closed square, two crossing lines.
    #[test]
    fn symbols_match_zoharas_decoration() {
        assert_eq!(symbol(WindowButton::Minimize, false, 5.0).len(), 1);
        let square = symbol(WindowButton::Maximize, false, 5.0);
        assert_eq!(square[0].first(), square[0].last());
        assert_eq!(symbol(WindowButton::Maximize, true, 5.0).len(), 2);
        assert_eq!(symbol(WindowButton::Close, false, 5.0).len(), 2);
    }
}
