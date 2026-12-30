use super::{Do, Job};
use crate::lang::{f, t};
use crate::widgets::*;
use egui::Ui;
use ut_system::{service_command, Disk, Firewall, Service, ServiceAction};

type Commands = Vec<(&'static str, String)>;

struct Facts {
    computer: Vec<(&'static str, String)>,
    disks: Vec<Disk>,
    services: Option<Vec<Service>>,
    errors: Option<Vec<String>>,
    firewall: Option<Firewall>,
    snapshots: Option<(&'static str, Commands)>,
}

#[derive(Default)]
pub struct System {
    facts: Job<Facts>,
    query: String,
}

impl System {
    pub fn show(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        self.facts.poll();
        if self.facts.done.is_none() && !self.facts.busy() {
            self.read(ui.ctx());
        }
        let Some(facts) = &self.facts.done else {
            note(ui, "Reading...");
            return;
        };
        for (name, value) in &facts.computer {
            pair(ui, name, value);
        }

        section(ui, "Disks");
        for d in &facts.disks {
            ui.label(format!("{}   {}", d.folder, f("{} of {} used", &[&ut_system::size(d.used), &ut_system::size(d.total)])));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
            let v = ui.visuals();
            let full = d.percent() >= 90;
            ui.painter().rect_filled(rect, 3.0, v.faint_bg_color);
            let used = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * f32::from(d.percent()) / 100.0, 6.0));
            ui.painter().rect_filled(used, 3.0, if full { v.error_fg_color } else { v.widgets.active.bg_fill });
        }

        if let Some(services) = &facts.services {
            section(ui, "Services");
            ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(t("Search services")).desired_width(ui.available_width() - 12.0));
            let query = self.query.trim().to_lowercase();
            // Without a search only what's worth a look: the failed ones.
            let shown: Vec<_> = services.iter().filter(|s| if query.is_empty() { s.failed } else { format!("{} {}", s.name, s.description).to_lowercase().contains(&query) }).take(12).collect();
            if shown.is_empty() {
                note(ui, if query.is_empty() { "None has failed. Search to find any other." } else { "Nothing found." });
            }
            for s in shown {
                separator(ui);
                ui.push_id(&s.name, |ui| {
                    ui.label(&s.name);
                    detail(ui, &format!("{}, {}", s.state, s.description));
                    across(ui, |ui| {
                        let running = s.state == "running";
                        let actions: &[(&str, ServiceAction)] = if running {
                            &[("Restart", ServiceAction::Restart), ("Stop", ServiceAction::Stop), ("Status", ServiceAction::Status), ("Log", ServiceAction::Log)]
                        } else {
                            &[("Start", ServiceAction::Start), ("Status", ServiceAction::Status), ("Log", ServiceAction::Log)]
                        };
                        for (name, what) in actions {
                            if action(ui, name).clicked() {
                                out.extend(service_command(&s.name, *what).map(Do::Run));
                            }
                        }
                    });
                });
            }
        }
        if let Some(fw) = &facts.firewall {
            section(ui, "Firewall");
            ui.label(format!("{}: {}", fw.name, t(if fw.active { "on" } else { "off" })));
            commands(ui, &fw.commands, out);
        }
        if let Some((name, list)) = &facts.snapshots {
            section(ui, "Snapshots");
            ui.label(*name);
            commands(ui, list, out);
        }
        if let Some(errors) = facts.errors.as_ref().filter(|e| !e.is_empty()) {
            section(ui, "Errors since the computer started");
            for e in errors.iter().rev().take(15) {
                let color = muted(ui);
                ui.add(egui::Label::new(egui::RichText::new(e.as_str()).monospace().size(11.5).color(color)).truncate()).on_hover_text(e);
            }
            if action(ui, "Show the whole log").clicked() {
                out.push(Do::Run("journalctl -b -p warning".into()));
            }
        }
        section(ui, "Asking for help");
        note(ui, "A support report is a text file about this computer and app. Names and passwords are taken out, and it goes nowhere by itself.");
        across(ui, |ui| {
            if button(ui, "Save a support report").clicked() {
                out.push(Do::SaveReport);
            }
            if button(ui, "Read again").clicked() {
                self.facts = Job::default();
            }
        });
    }

    fn read(&mut self, ctx: &egui::Context) {
        self.facts.start(ctx, || Facts {
            computer: ut_system::computer(),
            disks: ut_system::disks(),
            services: ut_system::services(),
            errors: ut_system::errors(60),
            firewall: ut_system::firewall(),
            snapshots: ut_system::snapshots(),
        });
    }
}

fn commands(ui: &mut Ui, list: &Commands, out: &mut Vec<Do>) {
    across(ui, |ui| {
        for (name, command) in list {
            if action(ui, name).on_hover_text(command).clicked() {
                out.push(Do::Run(command.clone()));
            }
        }
    });
}
