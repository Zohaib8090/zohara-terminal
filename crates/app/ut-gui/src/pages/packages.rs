use super::{Do, Job};
use crate::lang::{f, t};
use crate::widgets::*;
use egui::Ui;
use ut_system::packages::{self, Change, Package};

#[derive(Clone, Copy, PartialEq, Default)]
enum View {
    #[default]
    Find,
    Updates,
    Installed,
}

#[derive(Default)]
pub struct Packages {
    view: View,
    query: String,
    searched: String,
    typed_at: f64,
    found: Job<Vec<Package>>,
    updates: Job<Option<Vec<ut_plugin_package_manager::PendingUpdate>>>,
    installed: Job<Vec<(String, String)>>,
    missing: Option<bool>,
}

fn run(change: Change, out: &mut Vec<Do>) {
    if let Some(c) = packages::command(&change) {
        out.push(Do::Run(c));
    }
}

impl Packages {
    pub fn show(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        if *self.missing.get_or_insert_with(|| !packages::available()) {
            note(ui, "This page works with pacman, which isn't on this computer.");
            return;
        }
        note(ui, "Installing and removing happens in your terminal, where pacman lists every change and asks first.");
        choice(ui, &mut self.view, &[(View::Find, "Find"), (View::Updates, "Updates"), (View::Installed, "Installed")]);
        ui.add_space(4.0);
        match self.view {
            View::Find => self.find(ui, out),
            View::Updates => self.show_updates(ui, out),
            View::Installed => self.show_installed(ui, out),
        }
    }

    fn find(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        self.found.poll();
        let now = ui.input(|i| i.time);
        if search_box(ui, "package-search", &mut self.query, "Search packages").changed() {
            self.typed_at = now;
        }
        // Wait for a short stop in typing before asking pacman.
        let query = self.query.trim().to_string();
        if query != self.searched && !self.found.busy() {
            if now - self.typed_at > 0.3 {
                self.searched = query.clone();
                self.found.start(ui.ctx(), move || packages::search(&query));
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
            }
        }
        let Some(found) = self.found.done.as_ref().filter(|_| !self.searched.is_empty()) else { return };
        if found.is_empty() && !self.found.busy() {
            note(ui, "No package with these words.");
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for p in found.iter().take(80) {
                separator(ui);
                ui.push_id(&p.name, |ui| {
                    across(ui, |ui| {
                        ui.label(egui::RichText::new(&p.name).size(14.5));
                        let color = muted(ui);
                        ui.label(egui::RichText::new(&p.version).color(color).size(12.0));
                    });
                    detail(ui, &p.description);
                    if p.installed {
                        if action(ui, "Remove").clicked() {
                            run(Change::Remove(p.name.clone()), out);
                        }
                    } else if action(ui, "Install").clicked() {
                        run(Change::Install(p.name.clone()), out);
                    }
                });
            }
        });
    }

    fn show_updates(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        self.updates.poll();
        if self.updates.done.is_none() && !self.updates.busy() {
            self.updates.start(ui.ctx(), || {
                ut_system::has("checkupdates").then(|| ut_plugin_package_manager::parse_pending_updates(&ut_system::read("checkupdates", &["--nocolor"]).unwrap_or_default()))
            });
        }
        match &self.updates.done {
            None => note(ui, "Looking for updates..."),
            Some(None) => note(ui, "The list needs checkupdates, from the package pacman-contrib. Updating works without it."),
            Some(Some(list)) if list.is_empty() => note(ui, "Everything is up to date."),
            Some(Some(list)) => {
                ui.label(f("{} updates", &[&list.len().to_string()]));
            }
        }
        across(ui, |ui| {
            if main_button(ui, "Update everything").clicked() {
                run(Change::UpdateAll, out);
            }
            if button(ui, "Look again").clicked() {
                self.updates = Job::default();
            }
        });
        if let Some(Some(list)) = &self.updates.done {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for u in list {
                    ui.label(&u.name);
                    detail(ui, &format!("{} → {}", u.old_version, u.new_version));
                }
            });
        }
    }

    fn show_installed(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        self.installed.poll();
        if self.installed.done.is_none() && !self.installed.busy() {
            self.installed.start(ui.ctx(), packages::chosen);
        }
        search_box(ui, "installed-search", &mut self.query, "Search packages");
        note(ui, "Packages you chose yourself. The ones they brought along aren't listed.");
        let query = self.query.trim().to_lowercase();
        let list: Vec<_> = self.installed.done.iter().flatten().filter(|(n, _)| n.contains(&query)).collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 30.0, list.len(), |ui, range| {
            for (name, version) in &list[range] {
                across(ui, |ui| {
                    ui.label(name.as_str());
                    let color = muted(ui);
                    ui.label(egui::RichText::new(version.as_str()).color(color).size(12.0));
                    if action(ui, "Remove").on_hover_text(t("Pacman asks before removing")).clicked() {
                        run(Change::Remove(name.clone()), out);
                    }
                });
            }
        });
    }
}
