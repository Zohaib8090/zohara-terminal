use super::Do;
use crate::lang::{t, LANGUAGES};
use crate::settings::SettingsState;
use crate::widgets::*;
use egui::Ui;
use ut_theme::Theme;

#[derive(Clone, Copy, PartialEq, Default)]
enum View {
    #[default]
    Look,
    Shell,
    Safety,
    Keys,
    More,
}

#[derive(Default)]
pub struct Settings {
    view: View,
    fonts: Option<Vec<String>>,
    shells: Option<Vec<String>>,
}

impl Settings {
    pub fn show(&mut self, ui: &mut Ui, s: &mut SettingsState, themes: &[Theme], keys: &mut super::keys::Keys, out: &mut Vec<Do>) {
        let before = self.view;
        choice(ui, &mut self.view, &[(View::Look, "Look"), (View::Shell, "Shell"), (View::Safety, "Safety"), (View::Keys, "Keys"), (View::More, "More")]);
        if before != self.view {
            keys.stop();
        }
        if let Some(problem) = &s.status {
            let color = ui.visuals().error_fg_color;
            ui.add(egui::Label::new(egui::RichText::new(problem).color(color)).wrap());
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Sliders are saved when they're let go, everything else at once.
            let (changed, moving) = match self.view {
                View::Look => self.look(ui, s, themes),
                View::Shell => (self.shell(ui, s), false),
                View::Safety => (safety(ui, s), false),
                View::Keys => {
                    keys.show(ui, s, out);
                    (false, false)
                }
                View::More => (more(ui, s, out), false),
            };
            if changed {
                out.push(Do::Settings(!moving));
            }
        });
    }

    fn look(&mut self, ui: &mut Ui, s: &mut SettingsState, themes: &[Theme]) -> (bool, bool) {
        let mut c = false;
        section(ui, "Colours");
        let mut names = vec![("desktop".to_string(), t("Same as Zohara"))];
        names.extend(themes.iter().map(|x| (x.id.clone(), x.name.clone())));
        for (id, name) in &names {
            let theme = themes.iter().find(|x| &x.id == id).cloned().unwrap_or_else(ut_theme::desktop::zohara_theme);
            c |= theme_row(ui, name, &theme, s.theme == *id).clicked().then(|| s.theme = id.clone()).is_some();
        }
        note(ui, "Put theme files from Konsole or kitty into the themes folder to use them here.");

        section(ui, "Text");
        let fonts = self.fonts.get_or_insert_with(crate::look::monospace_families);
        let shown = if s.font_family.is_empty() { t("The desktop's font") } else { s.font_family.clone() };
        egui::ComboBox::from_id_salt("font").selected_text(shown).width(ui.available_width() - 16.0).show_ui(ui, |ui| {
            c |= ui.selectable_value(&mut s.font_family, String::new(), t("The desktop's font")).changed();
            for name in fonts.iter() {
                c |= ui.selectable_value(&mut s.font_family, name.clone(), name).changed();
            }
        });
        let mut moving = false;
        let mut slider = |ui: &mut Ui, name: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64| {
            let color = muted(ui);
            ui.label(egui::RichText::new(t(name)).size(12.5).color(color));
            ui.spacing_mut().slider_width = ui.available_width() - 90.0;
            let r = ui.add(egui::Slider::new(value, range).step_by(step));
            moving |= r.dragged();
            r.changed() || r.drag_stopped()
        };
        c |= slider(ui, "Size", &mut s.font_size, 8.0..=32.0, 0.5);
        c |= slider(ui, "Line height", &mut s.line_spacing, 0.9..=1.6, 0.05);
        c |= slider(ui, "How solid the background is", &mut s.opacity, 0.5..=1.0, 0.05);
        c |= switch(ui, "Join and order Urdu and Arabic letters", &mut s.right_to_left);

        section(ui, "Cursor");
        c |= choice(ui, &mut s.cursor_shape, &[(0, "Block"), (1, "Underline"), (2, "Bar")]);
        c |= switch(ui, "Blinking", &mut s.cursor_blink);

        section(ui, "Window");
        let languages: Vec<(String, &str)> = LANGUAGES.iter().map(|(id, name)| (id.to_string(), *name)).collect();
        across(ui, |ui| {
            for (id, name) in &languages {
                // Each language in its own script, whatever is chosen now.
                if ui.selectable_label(s.language == *id, ut_bidi::display(name, *id != "en")).clicked() && s.language != *id {
                    s.language = id.clone();
                    c = true;
                }
            }
        });
        c |= switch(ui, "Line with the folder at the bottom", &mut s.status_bar);
        c |= switch(ui, "Row of keys for touch screens", &mut s.key_bar);
        c |= switch(ui, "No animations or blinking", &mut s.reduced_motion);
        (c, moving)
    }

    fn shell(&mut self, ui: &mut Ui, s: &mut SettingsState) -> bool {
        let mut c = false;
        section(ui, "Shell");
        let shells = self.shells.get_or_insert_with(ut_shell::installed);
        c |= ui.selectable_value(&mut s.shell, String::new(), t("The one of my account")).changed();
        for shell in shells.iter() {
            c |= ui.selectable_value(&mut s.shell, shell.clone(), shell).changed();
        }
        note(ui, "New tabs use it. Tabs that are open keep theirs.");
        let r = field(ui, "Start in this folder", &mut s.starting_directory, "~");
        c |= r.lost_focus();
        c |= switch(ui, "Mark where each command begins and ends", &mut s.shell_marks);
        note(ui, "Works with Bash, Zsh and Fish. Your own setup files are read as usual and never changed.");
        c |= switch(ui, "Open the last tabs again", &mut s.restore_tabs);
        section(ui, "Lines kept to scroll back to");
        c |= choice(ui, &mut s.scrollback_lines, &[(1_000, "1,000"), (10_000, "10,000"), (100_000, "100,000")]);
        section(ui, "Tell me when a long command ends");
        c |= choice(ui, &mut s.notify_after, &[(0, "Never"), (20, "After 20 s"), (60, "After 1 min"), (300, "After 5 min")]);
        section(ui, "When a program rings the bell");
        c |= choice(ui, &mut s.bell_style, &[(0, "Nothing"), (1, "Flash"), (2, "Sound"), (3, "Both")]);
        c
    }
}

/// A theme's name beside its real colours.
fn theme_row(ui: &mut Ui, name: &str, theme: &Theme, chosen: bool) -> egui::Response {
    use crate::look::c32;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, name));
    let v = ui.visuals();
    let p = ui.painter();
    if response.hovered() || response.has_focus() {
        p.rect_filled(rect, 6.0, v.faint_bg_color);
    }
    let sample = egui::Rect::from_min_size(rect.right_center() - egui::vec2(142.0, 11.0), egui::vec2(136.0, 22.0));
    p.rect(sample, 4.0, c32(theme.background), v.widgets.noninteractive.bg_stroke);
    p.text(sample.left_center() + egui::vec2(7.0, 0.0), egui::Align2::LEFT_CENTER, "Aa", egui::FontId::monospace(12.0), c32(theme.foreground));
    for (i, color) in [1usize, 2, 3, 4, 5, 6].iter().enumerate() {
        p.rect_filled(egui::Rect::from_min_size(sample.min + egui::vec2(32.0 + i as f32 * 16.5, 6.0), egui::vec2(12.0, 10.0)), 2.0, c32(theme.ansi[*color]));
    }
    let mark = rect.left_center() + egui::vec2(9.0, 0.0);
    if chosen {
        p.circle_filled(mark, 4.0, v.hyperlink_color);
    }
    p.text(rect.left_center() + egui::vec2(22.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), v.widgets.noninteractive.fg_stroke.color);
    response
}

fn safety(ui: &mut Ui, s: &mut SettingsState) -> bool {
    let mut c = false;
    section(ui, "Ask before a command that");
    for (i, name) in ["could be risky at all", "is a common mistake", "can destroy files", "can destroy a whole disk"].iter().enumerate() {
        if ui.radio(s.sensitivity == i, t(name)).clicked() && s.sensitivity != i {
            s.sensitivity = i;
            c = true;
        }
    }
    if ui.radio(s.sensitivity == 4, t("Never ask")).clicked() && s.sensitivity != 4 {
        s.sensitivity = 4;
        c = true;
    }
    if s.sensitivity == 4 {
        note(ui, "Every command, paste and workflow step runs at once, also ones that delete everything.");
    } else {
        c |= switch(ui, "Type \"yes\" for the most destructive ones", &mut s.type_to_confirm);
    }
    section(ui, "Clipboard");
    c |= switch(ui, "Let programs copy to the clipboard", &mut s.allow_clipboard_write);
    note(ui, "For vim, tmux or a shell on another computer. Programs can never read it.");
    c |= choice(ui, &mut s.clear_clipboard_after, &[(0, "Keep what I copy"), (30, "Clear after 30 s"), (120, "After 2 min")]);
    section(ui, "History");
    c |= switch(ui, "Keep a history of my commands", &mut s.keep_history);
    note(ui, "Passwords and keys it recognises are left out. A command that starts with a space isn't kept.");
    section(ui, "Plugins");
    c |= switch(ui, "Load plugins", &mut s.plugins);
    note(ui, "Only ones signed by a publisher you trust, from the plugins folder. Changes count from the next start.");
    c
}

fn more(ui: &mut Ui, s: &mut SettingsState, out: &mut Vec<Do>) -> bool {
    let mut c = false;
    section(ui, "Assistant");
    let options: Vec<(String, &str)> = vec![("off".into(), "Off"), ("ollama".into(), "Ollama"), ("server".into(), "Another server")];
    if choice(ui, &mut s.assistant, &options) {
        c = true;
        let usual = ["http://127.0.0.1:11434", "http://127.0.0.1:8080", ""];
        if usual.contains(&s.assistant_address.trim()) {
            s.assistant_address = usual[usize::from(s.assistant == "server")].into();
        }
    }
    if s.assistant != "off" {
        c |= field(ui, "Address", &mut s.assistant_address, "").lost_focus();
        c |= field(ui, "Model", &mut s.assistant_model, "qwen3").lost_focus();
        if s.assistant == "server" {
            c |= field(ui, "Variable with the key", &mut s.assistant_key_variable, "MY_AI_KEY").lost_focus();
            note(ui, "Works with llama.cpp, LM Studio and services that speak the same way. The key is read from this environment variable and never saved.");
        }
    }
    section(ui, "Files");
    across(ui, |ui| {
        for (name, folder) in [("Settings folder", crate::desktop::config_dir()), ("Data folder", crate::desktop::data_dir())] {
            if action(ui, name).clicked() {
                let _ = std::fs::create_dir_all(&folder);
                out.push(Do::Open(folder.to_string_lossy().into_owned()));
            }
        }
    });
    section(ui, "Start over");
    if button(ui, "Reset all settings").clicked() {
        out.push(Do::Ask { question: t("Put every setting back to how it was at first?"), yes: "Reset", then: Box::new(Do::ResetSettings) });
    }
    ui.add_space(10.0);
    note(ui, "If the terminal ever won't start properly, run: ut-gui --safe");
    detail(ui, concat!("Zohara Terminal ", env!("CARGO_PKG_VERSION")));
    c
}
