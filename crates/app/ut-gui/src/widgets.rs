//! The pieces the pages are built from: plain rows on the window's own
//! colour, separated by thin lines. No cards, no icons standing in for
//! words, one accent colour used only for what is on or chosen.

use crate::lang::{is_rtl, t};
use egui::{pos2, vec2, Align, Color32, Layout, Rect, Response, RichText, Sense, Stroke, Ui};

/// Side by side, in reading direction.
pub fn across<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layout = if is_rtl() { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), ui.spacing().interact_size.y), layout.with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 13.0;
        add(ui)
    })
    .inner
}

/// Top to bottom, from the side reading starts on.
pub fn down<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layout = Layout::top_down(if is_rtl() { Align::Max } else { Align::Min });
    ui.with_layout(layout, add).inner
}

/// A page part's title.
pub fn section(ui: &mut Ui, name: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(t(name)).size(15.5));
    ui.add_space(2.0);
}

pub fn muted(ui: &Ui) -> Color32 {
    let v = ui.visuals();
    v.widgets.noninteractive.fg_stroke.color.lerp_to_gamma(v.panel_fill, 0.38)
}

/// Wrapped text. Right-to-left text is wrapped here, before its letters
/// are put in drawing order, since egui would break the reordered line and
/// put the sentence's end on top.
pub fn paragraph(ui: &mut Ui, text: &str, color: Color32, size: f32) {
    if !is_rtl() {
        ui.add(egui::Label::new(RichText::new(text).color(color).size(size)).wrap());
        return;
    }
    let font = egui::FontId::proportional(size);
    let width = ui.available_width();
    let mut line = String::new();
    let mut lines = Vec::new();
    for word in text.split_whitespace() {
        let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        let fits = ui.fonts(|f| f.layout_no_wrap(ut_bidi::display(&longer, true), font.clone(), color).size().x) <= width;
        if fits || line.is_empty() {
            line = longer;
        } else {
            lines.push(std::mem::replace(&mut line, word.to_string()));
        }
    }
    lines.push(line);
    for l in lines {
        ui.label(RichText::new(ut_bidi::display(&l, true)).color(color).size(size));
    }
}

/// Smaller explaining text under something.
pub fn note(ui: &mut Ui, text: &str) {
    let color = muted(ui);
    paragraph(ui, crate::lang::raw(text), color, 12.5);
}

/// Text that isn't translated (a program's own words), small and muted.
pub fn detail(ui: &mut Ui, text: &str) {
    let color = muted(ui);
    ui.add(egui::Label::new(RichText::new(text).color(color).size(12.5)).truncate()).on_hover_text(text);
}

/// A name and its value, the names in one column.
pub fn pair(ui: &mut Ui, name: &str, value: &str) {
    let color = muted(ui);
    let text = ui.visuals().widgets.noninteractive.fg_stroke.color;
    let width = ui.available_width();
    let column = 92.0;
    let galley = ui.fonts(|f| f.layout(value.to_string(), egui::FontId::proportional(13.5), text, width - column));
    let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y + 6.0), Sense::hover());
    let (at, align, left) = if is_rtl() { (rect.right_top(), egui::Align2::RIGHT_TOP, rect.right() - column - galley.size().x) } else { (rect.left_top(), egui::Align2::LEFT_TOP, rect.left() + column) };
    ui.painter().text(at + vec2(0.0, 1.0), align, t(name), egui::FontId::proportional(12.5), color);
    ui.painter().galley(pos2(left, rect.top()), galley, text);
}

/// Words that act when pressed, without a button's box: for the actions in
/// a row, where boxes would be louder than what they act on.
pub fn action(ui: &mut Ui, name: &str) -> Response {
    let accent = ui.visuals().hyperlink_color;
    let words = RichText::new(t(name)).size(13.5);
    let r = ui.add(egui::Button::new(words.color(accent)).frame(false).min_size(vec2(0.0, 26.0)));
    if r.hovered() || r.has_focus() {
        ui.painter().hline(r.rect.x_range(), r.rect.center().y + 9.0, Stroke::new(1.0_f32, accent));
    }
    r
}

/// The button for what a page is mainly for.
pub fn main_button(ui: &mut Ui, name: &str) -> Response {
    let v = ui.visuals();
    let (fill, text) = (v.widgets.active.bg_fill, v.widgets.active.fg_stroke.color);
    ui.add(egui::Button::new(RichText::new(t(name)).color(text)).fill(fill))
}

pub fn button(ui: &mut Ui, name: &str) -> Response {
    ui.button(t(name))
}

pub fn separator(ui: &mut Ui) {
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, line);
}

/// An on/off setting: the words, and a switch at the far end. The whole
/// row can be pressed.
pub fn switch(ui: &mut Ui, name: &str, on: &mut bool) -> bool {
    let words = t(name);
    let (rect, mut response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, &words));
    let v = ui.visuals().clone();
    let (w, h) = (38.0, 20.0);
    let left = if is_rtl() { rect.left() + 2.0 } else { rect.right() - w - 2.0 };
    let track = Rect::from_min_size(pos2(left, rect.center().y - h / 2.0), vec2(w, h));
    let how = ui.ctx().animate_bool_responsive(response.id, *on);
    let fill = v.widgets.hovered.bg_fill.lerp_to_gamma(v.widgets.active.bg_fill, how);
    let p = ui.painter();
    p.rect_filled(track, h / 2.0, fill);
    p.circle_filled(pos2(track.left() + h / 2.0 + how * (w - h), track.center().y), h / 2.0 - 3.0, if *on { v.widgets.active.fg_stroke.color } else { v.widgets.inactive.fg_stroke.color });
    if response.has_focus() {
        p.rect_stroke(track.expand(2.5), h / 2.0 + 2.5, Stroke::new(1.5_f32, v.hyperlink_color));
    }
    let (at, align) = if is_rtl() { (rect.right() - 2.0, egui::Align2::RIGHT_CENTER) } else { (rect.left() + 2.0, egui::Align2::LEFT_CENTER) };
    p.text(pos2(at, rect.center().y), align, words, egui::FontId::proportional(14.0), v.widgets.noninteractive.fg_stroke.color);
    response.changed()
}

/// One of a few named choices, all visible.
pub fn choice<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    across(ui, |ui| {
        for (option, name) in options {
            if ui.selectable_label(value == option, t(name)).clicked() && value != option {
                *value = option.clone();
                changed = true;
            }
        }
    });
    changed
}

/// A line of text to fill in, with its name above.
pub fn field(ui: &mut Ui, name: &str, value: &mut String, hint: &str) -> Response {
    let color = muted(ui);
    ui.label(RichText::new(t(name)).color(color).size(12.5));
    ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(ui.available_width() - 12.0).margin(vec2(8.0, 6.0)))
}

/// A search box that takes the keyboard when it appears.
pub fn search_box(ui: &mut Ui, id: &str, value: &mut String, hint: &str) -> Response {
    let r = ui.add(egui::TextEdit::singleline(value).id(egui::Id::new(id)).hint_text(t(hint)).desired_width(ui.available_width() - 12.0).margin(vec2(8.0, 6.0)));
    if ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    r
}

/// Something in fixed-width letters, cut off at the end if it's long.
pub fn code(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Label::new(RichText::new(text).monospace().size(13.0)).truncate().sense(Sense::click())).on_hover_text(RichText::new(text).monospace())
}
