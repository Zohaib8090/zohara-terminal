use super::Do;
use crate::lang::f;
use crate::widgets::*;
use egui::Ui;
use std::path::PathBuf;
use std::time::Instant;
use ut_daemon::client;
use ut_daemon::SessionInfo;

/// Shells that keep running after the window closes, through `zohara
/// session` in a tab.
#[derive(Default)]
pub struct Sessions {
    list: Vec<SessionInfo>,
    read: Option<Instant>,
    name: String,
}

/// The `zohara` program next to this one, or the installed one.
fn zohara() -> String {
    let beside = std::env::current_exe().ok().map(|p| p.with_file_name("zohara")).filter(|p| p.exists());
    beside.unwrap_or_else(|| PathBuf::from("zohara")).to_string_lossy().into_owned()
}

fn session(what: &str, name: &str) -> Do {
    Do::Program { name: name.to_string(), program: zohara(), args: vec!["session".into(), what.into(), name.to_string()] }
}

impl Sessions {
    pub fn reload(&mut self) {
        self.read = None;
    }

    pub fn show(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        if self.read.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.list = client::list(&client::socket_path());
            self.read = Some(Instant::now());
        }
        note(ui, "These keep running when their tab or the whole window is closed, until you end them or turn the computer off.");
        ui.add_space(4.0);
        for s in &self.list {
            separator(ui);
            ui.label(egui::RichText::new(&s.name).size(14.5));
            let age = super::ago(s.created_at);
            across(ui, |ui| {
                let color = muted(ui);
                ui.label(egui::RichText::new(age).color(color).size(12.5));
                if action(ui, "Connect").clicked() {
                    out.push(session("attach", &s.name));
                }
                if action(ui, "End").clicked() {
                    out.push(Do::Ask { question: f("End the session \"{}\" and what runs in it?", &[&s.name]), yes: "End", then: Box::new(Do::CloseSession(s.name.clone())) });
                }
            });
        }
        section(ui, "New session");
        field(ui, "Name", &mut self.name, "build");
        let name = self.name.trim().to_string();
        let free = !name.is_empty() && !name.starts_with('-') && name.chars().count() <= 40 && !self.list.iter().any(|s| s.name == name);
        if ui.add_enabled_ui(free, |ui| main_button(ui, "Start")).inner.clicked() {
            out.push(session("new", &name));
            self.name.clear();
        }
    }
}
