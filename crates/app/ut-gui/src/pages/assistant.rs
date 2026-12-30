use super::{Do, Job};
use crate::lang::{f, t};
use crate::settings::SettingsState;
use crate::widgets::*;
use egui::Ui;
use ut_plugin_ai::{command_prompt, AiProvider, ChatServerProvider, OllamaProvider, Suggestion};

#[derive(Default)]
pub struct Assistant {
    question: String,
    /// Send the end of the terminal's text along. Off each time the app
    /// starts: it's a choice for one question, not a setting.
    include: bool,
    answer: Job<Result<Suggestion, String>>,
}

impl Assistant {
    pub fn show(&mut self, ui: &mut Ui, settings: &SettingsState, visible: impl Fn() -> String, out: &mut Vec<Do>) {
        self.answer.poll();
        if settings.assistant == "off" {
            note(ui, "The assistant is off. It can use Ollama on this computer, or a server you choose in the settings.");
            if button(ui, "Open settings").clicked() {
                out.push(Do::Page(super::Page::Settings));
            }
            return;
        }
        note(ui, "It only suggests. Nothing it writes runs until you press Enter yourself.");
        ui.add(egui::TextEdit::multiline(&mut self.question).desired_rows(3).hint_text(t("How do I...?")).desired_width(ui.available_width() - 12.0));
        switch(ui, "Send what the terminal shows, too", &mut self.include);
        if self.include {
            note(ui, "Passwords and keys it recognises are taken out first. Look over the screen for anything else private.");
        }
        across(ui, |ui| {
            let ready = !self.question.trim().is_empty() && !self.answer.busy() && !settings.assistant_model.trim().is_empty();
            if ui.add_enabled_ui(ready, |ui| main_button(ui, "Ask")).inner.clicked() {
                let context = if self.include { ut_secrets::redact(&visible()) } else { String::new() };
                let prompt = command_prompt(&ut_secrets::redact(self.question.trim()), &context);
                let provider = provider(settings);
                self.answer.done = None;
                self.answer.start(ui.ctx(), move || provider.generate(&prompt).map(|a| Suggestion::parse(&a)).map_err(|e| e.to_string()));
            }
            if self.answer.busy() {
                ui.label(t("Thinking..."));
            }
        });
        if settings.assistant_model.trim().is_empty() {
            note(ui, "Choose a model in the settings first.");
        }
        let color = ui.visuals().widgets.noninteractive.fg_stroke.color;
        match &self.answer.done {
            Some(Ok(s)) => {
                separator(ui);
                ui.add(egui::Label::new(egui::RichText::new(&s.explanation).color(color)).wrap());
                if let Some(c) = &s.command {
                    code(ui, c);
                    across(ui, |ui| {
                        if action(ui, "Put it on the command line").clicked() {
                            out.push(Do::Type(c.clone()));
                        }
                        if action(ui, "Copy").clicked() {
                            out.push(Do::Copy(c.clone()));
                        }
                    });
                }
            }
            Some(Err(e)) => note_error(ui, &f("No answer: {}", &[e])),
            None => {}
        }
    }
}

fn note_error(ui: &mut Ui, text: &str) {
    let color = ui.visuals().error_fg_color;
    ui.add(egui::Label::new(egui::RichText::new(text).color(color).size(13.0)).wrap());
}

fn provider(s: &SettingsState) -> Box<dyn AiProvider + Send> {
    let (address, model) = (s.assistant_address.trim().to_string(), s.assistant_model.trim().to_string());
    if s.assistant == "server" {
        let key = std::env::var(s.assistant_key_variable.trim()).ok();
        Box::new(ChatServerProvider::new(address, model, key))
    } else {
        Box::new(OllamaProvider::new(address, model))
    }
}
