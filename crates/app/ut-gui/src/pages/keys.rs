//! The shortcuts: which style, every key, and changing them. Shown as a
//! page of its own and as a part of the settings.

use super::Do;
use crate::lang::{filled, raw, shown, t};
use crate::settings::SettingsState;
use crate::widgets::*;
use egui::{pos2, vec2, Align2, FontId, RichText, Sense, Ui};
use ut_input::shortcuts::{Refusal, Shortcut, ACTIONS};

#[derive(Default)]
pub struct Keys {
    /// The action whose new key is being waited for.
    recording: Option<&'static str>,
    /// Why the key that was pressed needs another look.
    problem: Option<Problem>,
    name: Option<String>,
    search: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Problem {
    Refused(Refusal),
    /// Another action has it.
    Taken(Shortcut, &'static str),
    /// The shell would lose it.
    Shell(Shortcut),
}

/// The words for an action.
pub fn name_of(action: &str) -> &'static str {
    ACTIONS.iter().find(|a| a.1 == action).map_or("", |a| a.2)
}

/// The name of a set that starts with the first changed key.
fn first_name() -> String {
    raw("My shortcuts").to_string()
}

impl Keys {
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn stop(&mut self) {
        self.recording = None;
        self.problem = None;
    }

    /// A key was pressed while one was waited for. True once it's set.
    pub fn press(&mut self, pressed: Shortcut, s: &mut SettingsState) -> bool {
        let Some(action) = self.recording else { return false };
        if pressed.key == ut_input::Key::Escape && pressed.mods.is_none() {
            self.stop();
            return false;
        }
        let other = s.keys().action(pressed.key, pressed.mods).filter(|a| *a != action);
        self.problem = if let Some(why) = pressed.refused(action) {
            Some(Problem::Refused(why))
        } else if let Some(other) = other {
            Some(Problem::Taken(pressed, other))
        } else if pressed.used_by_shell() && !matches!(action, "copy" | "paste") && !s.keys().of(action).contains(&pressed) {
            Some(Problem::Shell(pressed))
        } else {
            None
        };
        if self.problem.is_some() {
            return false;
        }
        s.set_keys(action, &[pressed], &first_name());
        self.stop();
        true
    }

    pub fn show(&mut self, ui: &mut Ui, s: &mut SettingsState, out: &mut Vec<Do>) {
        let before = (s.shortcuts.clone(), s.shortcut_sets.clone());
        section(ui, "Style");
        self.styles(ui, s);
        ui.add_space(8.0);
        let hint = t("Find a shortcut");
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(hint).desired_width(ui.available_width() - 12.0).margin(vec2(8.0, 6.0)));
        let wanted = self.search.trim().to_lowercase();
        let keys = s.keys();
        let mut group = "";
        for (part, action, name) in ACTIONS {
            let all = keys.of(action).iter().map(Shortcut::to_string).collect::<Vec<_>>().join(", ");
            let matches = [name, raw(name), all.as_str()].iter().any(|x| x.to_lowercase().contains(&wanted));
            if !matches && self.recording != Some(action) {
                continue;
            }
            if group != *part {
                group = part;
                section(ui, part);
            }
            self.row(ui, s, action, name, &all);
        }
        section(ui, "Mouse");
        for (name, key) in [("Open a link", "Ctrl+click"), ("Larger or smaller text", "Ctrl+wheel"), ("Select in a program that uses the mouse", "Shift+drag")] {
            line(ui, name, key, false, Sense::hover());
        }
        if before != (s.shortcuts.clone(), s.shortcut_sets.clone()) {
            out.push(Do::Settings(true));
        }
    }

    fn styles(&mut self, ui: &mut Ui, s: &mut SettingsState) {
        let now = s.shortcuts.clone().unwrap_or_else(|| s.shortcut_style().id().into());
        let mut chosen = None;
        across(ui, |ui| {
            for (id, name) in [("linux", "Linux"), ("windows", "Windows")] {
                if ui.selectable_label(now == id, name).clicked() {
                    chosen = Some(id.to_string());
                }
            }
            for name in s.shortcut_sets.keys() {
                if ui.selectable_label(now == *name, name).clicked() {
                    chosen = Some(name.clone());
                }
            }
        });
        if let Some(id) = chosen {
            self.stop();
            self.name = None;
            s.shortcuts = Some(id);
        }
        match s.own_set().map(|(name, set)| (name.to_string(), set.style.clone())) {
            None if now == "windows" => note(ui, "Ctrl+C copies while text is selected and stops a program when none is. Ctrl+V pastes."),
            None => note(ui, "As in other terminals on Linux. Ctrl+C always stops a program, so copying is Ctrl+Shift+C."),
            Some((_, style)) => {
                let color = muted(ui);
                let from = if style == "windows" { "Windows" } else { "Linux" };
                paragraph(ui, &filled("Your own set. What you haven't changed is as in the {} style.", &[from]), color, 12.5);
            }
        }
        let own = s.own_set().map(|(n, _)| n.to_string());
        across(ui, |ui| {
            if action(ui, "New set of my own").clicked() {
                s.new_set(&first_name());
            }
            if let Some(name) = &own {
                if action(ui, "Rename").clicked() {
                    self.name = Some(name.clone());
                }
                if action(ui, "Delete").clicked() {
                    self.stop();
                    s.delete_set();
                }
            }
        });
        if let Some(name) = &mut self.name {
            let r = field(ui, "Name", name, "");
            if r.lost_focus() {
                let name = self.name.take().unwrap_or_default();
                s.rename_set(&name);
            } else if !r.has_focus() {
                r.request_focus();
            }
        }
    }

    fn row(&mut self, ui: &mut Ui, s: &mut SettingsState, action_id: &'static str, name: &str, keys: &str) {
        let open = self.recording == Some(action_id);
        if line(ui, name, if keys.is_empty() { "" } else { keys }, open, Sense::click()).clicked() {
            self.problem = None;
            self.recording = (!open).then_some(action_id);
            return;
        }
        if !open {
            return;
        }
        ui.indent("change", |ui| {
            let warn = ui.visuals().warn_fg_color;
            let mut done = false;
            match self.problem {
                None => note(ui, "Press the new keys now. Esc leaves it as it is."),
                Some(Problem::Refused(Refusal::Typing)) => paragraph(ui, raw("This key is needed for typing. Hold Ctrl or Alt with it, or use F1 to F12."), warn, 13.0),
                Some(Problem::Refused(Refusal::StopsPrograms)) => paragraph(ui, raw("Ctrl+C stops programs, so only Copy can share it."), warn, 13.0),
                Some(Problem::Taken(key, other)) => {
                    paragraph(ui, &filled("{} is already used for: {}", &[&key.to_string(), raw(name_of(other))]), warn, 13.0);
                    if action(ui, "Use it here instead").clicked() {
                        s.set_keys(action_id, &[key], &first_name());
                        done = true;
                    }
                }
                Some(Problem::Shell(key)) => {
                    paragraph(ui, &filled("The shell and editors have their own use for {}, and wouldn't get it any more.", &[&key.to_string()]), warn, 13.0);
                    if action(ui, "Use it anyway").clicked() {
                        s.set_keys(action_id, &[key], &first_name());
                        done = true;
                    }
                }
            }
            across(ui, |ui| {
                let changed = s.own_set().is_some_and(|(_, set)| set.keys.contains_key(action_id));
                if changed && action(ui, "Usual keys").clicked() {
                    s.usual_keys(action_id, &first_name());
                    done = true;
                }
                if !keys.is_empty() && action(ui, "No keys").clicked() {
                    s.set_keys(action_id, &[], &first_name());
                    done = true;
                }
                if action(ui, "Cancel").clicked() {
                    done = true;
                }
            });
            if done {
                self.stop();
            }
        });
        ui.add_space(6.0);
    }
}

/// A name and its keys, across the whole width.
fn line(ui: &mut Ui, name: &str, keys: &str, open: bool, sense: Sense) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), sense);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} {keys}", shown(raw(name)))));
    let v = ui.visuals().clone();
    if open || (sense.click && (r.hovered() || r.has_focus())) {
        ui.painter().rect_filled(rect.expand2(vec2(4.0, 0.0)), 5.0, v.faint_bg_color);
    }
    let rtl = crate::lang::is_rtl();
    let (near, far) = if rtl { (rect.right(), rect.left()) } else { (rect.left(), rect.right()) };
    let (start, end) = if rtl { (Align2::RIGHT_CENTER, Align2::LEFT_CENTER) } else { (Align2::LEFT_CENTER, Align2::RIGHT_CENTER) };
    let text = v.widgets.noninteractive.fg_stroke.color;
    let words = ui.painter().text(pos2(near, rect.center().y), start, t(name), FontId::proportional(14.0), text);
    // Two keys can be longer than the row: then the first is enough here.
    let font = FontId::monospace(12.5);
    let room = rect.width() - words.width() - 14.0;
    let fits = |s: &str| ui.fonts(|fonts| fonts.layout_no_wrap(s.to_string(), font.clone(), text).size().x) <= room;
    let shown_keys = if fits(keys) { keys } else { keys.split(", ").next().unwrap_or(keys) };
    ui.painter().text(pos2(far, rect.center().y), end, shown_keys, font, if open { v.hyperlink_color } else { muted(ui) });
    if shown_keys != keys {
        return r.on_hover_text(RichText::new(keys).monospace());
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> Shortcut {
        Shortcut::parse(text).unwrap()
    }

    #[test]
    fn a_pressed_key_is_checked_before_it_counts() {
        let mut s = SettingsState::safe();
        let mut keys = Keys { recording: Some("find"), ..Default::default() };
        assert!(!keys.press(key("X"), &mut s));
        assert_eq!(keys.problem, Some(Problem::Refused(Refusal::Typing)));
        assert!(!keys.press(key("Ctrl+C"), &mut s));
        assert_eq!(keys.problem, Some(Problem::Refused(Refusal::StopsPrograms)));
        assert!(!keys.press(key("Ctrl+Shift+T"), &mut s));
        assert_eq!(keys.problem, Some(Problem::Taken(key("Ctrl+Shift+T"), "new-tab")));
        assert!(!keys.press(key("Ctrl+R"), &mut s));
        assert_eq!(keys.problem, Some(Problem::Shell(key("Ctrl+R"))));
        assert_eq!(s.own_set(), None, "nothing was changed so far");
        assert!(keys.press(key("F3"), &mut s));
        assert!(!keys.is_recording());
        assert_eq!(s.keys().text("find"), "F3");
        assert_eq!(s.own_set().unwrap().0, "My shortcuts");
    }

    #[test]
    fn esc_leaves_the_key_as_it_was() {
        let mut s = SettingsState::safe();
        let mut keys = Keys { recording: Some("find"), ..Default::default() };
        assert!(!keys.press(key("Esc"), &mut s));
        assert!(!keys.is_recording() && s.own_set().is_none());
    }
}
