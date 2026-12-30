use super::{ago, Do};
use crate::lang::t;
use crate::widgets::*;
use egui::Ui;
use ut_history::store::Store;

/// What the window knows about the history right now.
pub enum Source<'a> {
    Open(&'a Store),
    Locked,
    Off,
}

#[derive(Default)]
pub struct History {
    pub query: String,
    starred: bool,
    passphrase: String,
    wants_lock: bool,
}

impl History {
    pub fn show(&mut self, ui: &mut Ui, source: Source, touch: bool, out: &mut Vec<Do>) {
        let store = match source {
            Source::Open(s) => s,
            Source::Locked => {
                note(ui, "Your history is locked. Type its password to open it.");
                let r = ui.add(egui::TextEdit::singleline(&mut self.passphrase).password(true).desired_width(ui.available_width() - 12.0));
                if (main_button(ui, "Open history").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))) && !self.passphrase.is_empty() {
                    out.push(Do::UnlockHistory(std::mem::take(&mut self.passphrase)));
                }
                return;
            }
            Source::Off => {
                note(ui, "The history is turned off, so nothing you run is kept.");
                if button(ui, "Open settings").clicked() {
                    out.push(Do::Page(super::Page::Settings));
                }
                return;
            }
        };
        search_box(ui, "history-search", &mut self.query, "Search commands");
        choice(ui, &mut self.starred, &[(false, "All"), (true, "Saved")]);
        ui.add_space(4.0);

        let mut seen = std::collections::HashSet::new();
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(String::from).collect();
        let entries: Vec<_> = store
            .history
            .all()
            .iter()
            .rev()
            .filter(|e| !e.private && (!self.starred || e.favorite))
            .filter(|e| {
                let text = e.command.to_lowercase();
                words.iter().all(|w| text.contains(w.as_str()))
            })
            .filter(|e| seen.insert(e.command.as_str()))
            .take(300)
            .collect();
        if entries.is_empty() {
            note(ui, if self.starred { "Commands you save are kept here." } else { "Nothing here yet." });
        }
        let height = (ui.available_height() - 78.0).max(120.0);
        egui::ScrollArea::vertical().max_height(height).auto_shrink([false, false]).show_rows(ui, 52.0, entries.len(), |ui, range| {
            for e in &entries[range] {
                ui.push_id((&e.command, e.timestamp), |ui| {
                    ui.set_height(52.0);
                    // The words to press come with the pointer: a column of
                    // the same three on every row would drown the commands.
                    let row = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(ui.available_width(), 52.0));
                    let near = touch || ui.rect_contains_pointer(row);
                    if code(ui, &e.command).on_hover_text(t("Put it on the command line")).clicked() {
                        out.push(Do::Type(e.command.clone()));
                    }
                    across(ui, |ui| {
                        let mut words = ago(e.timestamp);
                        if let Some(code) = e.exit_status.filter(|c| *c != 0) {
                            words.push_str(&format!("  {} {code}", t("failed with")));
                        }
                        let color = muted(ui);
                        ui.label(egui::RichText::new(words).color(color).size(12.0));
                        if !near {
                            return;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if action(ui, "Forget").clicked() {
                                out.push(Do::ForgetCommand(e.command.clone()));
                            }
                            if action(ui, "Copy").clicked() {
                                out.push(Do::Copy(e.command.clone()));
                            }
                            if action(ui, if e.favorite { "Unsave" } else { "Save" }).clicked() {
                                out.push(Do::StarCommand(e.command.clone(), !e.favorite));
                            }
                        });
                    });
                });
            }
        });
        separator(ui);
        across(ui, |ui| {
            if action(ui, "Bring in my shell's history").clicked() {
                out.push(Do::ImportHistory);
            }
            if action(ui, "Clear all").clicked() {
                out.push(Do::Ask { question: t("Delete the whole command history?"), yes: "Delete", then: Box::new(Do::ClearHistory) });
            }
            if store.is_encrypted() {
                if action(ui, "Remove the password").clicked() {
                    out.push(Do::RemoveHistoryLock);
                }
            } else if action(ui, "Lock with a password").clicked() {
                self.wants_lock = !self.wants_lock;
            }
        });
        if self.wants_lock && !store.is_encrypted() {
            across(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.passphrase).password(true).hint_text(t("New password")).desired_width(180.0));
                if ui.add_enabled(self.passphrase.chars().count() >= 4, egui::Button::new(t("Lock"))).clicked() {
                    out.push(Do::LockHistory(std::mem::take(&mut self.passphrase)));
                    self.wants_lock = false;
                }
            });
            note(ui, "The password can't be recovered. Without it the history can't be opened.");
        }
    }
}
