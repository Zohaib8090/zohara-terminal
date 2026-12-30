use super::Do;
use crate::lang::{f, t};
use crate::widgets::*;
use egui::Ui;
use std::path::{Path, PathBuf};
use std::time::Duration;
use ut_plugin_workflow::export::{export, ScriptTarget};
use ut_plugin_workflow::{OnFailure, Step, Workflow};
use ut_tui::runner::Runner;

/// Workflows as files, one each, that can also be edited by hand.
pub struct Files {
    folder: PathBuf,
}

impl Files {
    pub fn new(folder: PathBuf) -> Self {
        Files { folder }
    }

    /// The file for a name: letters and digits of any script are kept, the
    /// rest becomes "-", so a name can't reach outside the folder.
    fn path(&self, name: &str) -> PathBuf {
        let stem: String = name.trim().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        self.folder.join(format!("{stem}.yaml"))
    }

    pub fn all(&self) -> Vec<Workflow> {
        let Ok(files) = std::fs::read_dir(&self.folder) else { return Vec::new() };
        let mut out: Vec<Workflow> = files
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "yaml" || x == "yml"))
            .filter_map(|e| Workflow::from_yaml(&std::fs::read_to_string(e.path()).ok()?).ok())
            .collect();
        out.sort_by_key(|w| w.name.to_lowercase());
        out
    }

    pub fn save(&self, workflow: &Workflow) -> Result<(), String> {
        let text = workflow.to_yaml().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        std::fs::write(self.path(&workflow.name), text).map_err(|e| e.to_string())
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        std::fs::remove_file(self.path(name)).map_err(|e| e.to_string())
    }

    pub fn exists(&self, name: &str) -> bool {
        self.path(name).exists()
    }
}

/// A workflow being written, as the text fields hold it.
#[derive(Default, Clone)]
struct Draft {
    /// The name it's saved under now, if it is.
    saved_as: Option<String>,
    name: String,
    variables: Vec<(String, String)>,
    steps: Vec<DraftStep>,
}

#[derive(Default, Clone)]
struct DraftStep {
    command: String,
    keep_going: bool,
    attempts: u32,
    minutes: u32,
}

impl Draft {
    fn new() -> Self {
        Draft { steps: vec![DraftStep { attempts: 1, ..Default::default() }], ..Default::default() }
    }

    fn from(w: &Workflow) -> Self {
        let mut variables: Vec<_> = w.variables.clone().into_iter().collect();
        variables.sort();
        Draft {
            saved_as: Some(w.name.clone()),
            name: w.name.clone(),
            variables,
            steps: w
                .steps
                .iter()
                .map(|s| DraftStep {
                    command: s.command.clone(),
                    keep_going: s.on_failure == OnFailure::Continue,
                    attempts: s.max_attempts.max(1),
                    minutes: s.timeout.map_or(0, |t| (t.as_secs().div_ceil(60)) as u32),
                })
                .collect(),
        }
    }

    fn workflow(&self) -> Workflow {
        let mut w = Workflow::new(self.name.trim());
        for (k, v) in self.variables.iter().filter(|(k, _)| !k.trim().is_empty()) {
            w = w.with_variable(k.trim(), v.clone());
        }
        for s in self.steps.iter().filter(|s| !s.command.trim().is_empty()) {
            let command = s.command.trim();
            let name = command.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
            let mut step = Step::new(name, command).with_retry(s.attempts);
            if s.keep_going {
                step = step.continue_on_failure();
            }
            if s.minutes > 0 {
                step = step.with_timeout(Duration::from_secs(u64::from(s.minutes) * 60));
            }
            w = w.with_step(step);
        }
        w
    }
}

#[derive(Default)]
pub struct Workflows {
    list: Option<Vec<Workflow>>,
    draft: Option<Draft>,
    /// Asked for before a run: the workflow and its variables' values.
    starting: Option<(Workflow, Vec<(String, String)>)>,
}

impl Workflows {
    pub fn reload(&mut self) {
        self.list = None;
    }

    pub fn list(&mut self, files: &Files) -> &[Workflow] {
        self.list.get_or_insert_with(|| files.all())
    }

    /// Start a new workflow from commands that were just run.
    pub fn draft_from(&mut self, commands: &[String]) {
        let mut d = Draft::new();
        d.steps = commands.iter().map(|c| DraftStep { command: c.clone(), attempts: 1, ..Default::default() }).collect();
        self.draft = Some(d);
    }

    /// Run at once, or first ask for the values it needs.
    pub fn begin(&mut self, w: &Workflow, out: &mut Vec<Do>) {
        if w.variables.is_empty() {
            out.push(Do::Workflow(w.clone()));
        } else {
            let mut values: Vec<_> = w.variables.clone().into_iter().collect();
            values.sort();
            self.starting = Some((w.clone(), values));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, files: &Files, running: Option<&Runner>, recent: &[String], out: &mut Vec<Do>) {
        if let Some(r) = running {
            progress(ui, r);
        }
        if self.draft.is_some() {
            self.editor(ui, files, out);
            return;
        }
        if let Some((w, values)) = &mut self.starting {
            section(ui, "Before it starts");
            for (name, value) in values.iter_mut() {
                ui.label(egui::RichText::new(name.as_str()).size(12.5));
                ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width() - 12.0));
            }
            let mut done = false;
            across(ui, |ui| {
                if main_button(ui, "Run").clicked() {
                    let mut ready = w.clone();
                    ready.variables = values.iter().cloned().collect();
                    out.push(Do::Workflow(ready));
                    done = true;
                }
                done |= button(ui, "Cancel").clicked();
            });
            if done {
                self.starting = None;
            }
            return;
        }
        note(ui, "Commands that run one after another in your terminal. Risky steps still ask first.");
        across(ui, |ui| {
            if main_button(ui, "New workflow").clicked() {
                self.draft = Some(Draft::new());
            }
            if recent.len() > 1 && button(ui, "From my last commands").clicked() {
                self.draft_from(recent);
            }
        });
        ui.add_space(6.0);
        let list = self.list(files).to_vec();
        for w in &list {
            separator(ui);
            ui.label(egui::RichText::new(&w.name).size(14.5));
            detail(ui, &w.steps.iter().map(|s| s.command.as_str()).collect::<Vec<_>>().join("  ·  "));
            across(ui, |ui| {
                if action(ui, "Run").clicked() {
                    self.begin(w, out);
                }
                if action(ui, "Edit").clicked() {
                    self.draft = Some(Draft::from(w));
                }
                if action(ui, "Save as script").clicked() {
                    out.push(script(w));
                }
                if action(ui, "Delete").clicked() {
                    out.push(Do::Ask { question: f("Delete the workflow \"{}\"?", &[&w.name]), yes: "Delete", then: Box::new(Do::DeleteWorkflow(w.name.clone())) });
                }
            });
        }
    }

    fn editor(&mut self, ui: &mut Ui, files: &Files, out: &mut Vec<Do>) {
        let Some(d) = &mut self.draft else { return };
        field(ui, "Name", &mut d.name, "");
        section(ui, "Steps");
        let mut remove = None;
        let mut up = None;
        for (i, s) in d.steps.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                across(ui, |ui| {
                    ui.label(format!("{}", i + 1));
                    ui.add(egui::TextEdit::singleline(&mut s.command).font(egui::TextStyle::Monospace).hint_text("make build").desired_width(ui.available_width() - 14.0));
                });
                across(ui, |ui| {
                    ui.label(egui::RichText::new(t("Tries")).size(12.5));
                    ui.add(egui::DragValue::new(&mut s.attempts).range(1..=20));
                    ui.label(egui::RichText::new(t("Minutes at most")).size(12.5)).on_hover_text(t("0 means no limit"));
                    ui.add(egui::DragValue::new(&mut s.minutes).range(0..=600));
                    if i > 0 && action(ui, "Up").clicked() {
                        up = Some(i);
                    }
                    if action(ui, "Remove").clicked() {
                        remove = Some(i);
                    }
                });
                switch(ui, "Go on if this step fails", &mut s.keep_going);
                separator(ui);
            });
        }
        if let Some(i) = up {
            d.steps.swap(i, i - 1);
        }
        if let Some(i) = remove {
            d.steps.remove(i);
        }
        if action(ui, "Add a step").clicked() {
            d.steps.push(DraftStep { attempts: 1, ..Default::default() });
        }
        section(ui, "Values to ask for");
        note(ui, "A step can use a value as {{NAME}}. You are asked for it each time.");
        let mut remove = None;
        for (i, (name, value)) in d.variables.iter_mut().enumerate() {
            ui.push_id(("v", i), |ui| {
                across(ui, |ui| {
                    ui.add(egui::TextEdit::singleline(name).hint_text("NAME").desired_width(110.0));
                    ui.add(egui::TextEdit::singleline(value).hint_text(t("usual value")).desired_width(130.0));
                    if action(ui, "Remove").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            d.variables.remove(i);
        }
        if action(ui, "Add a value").clicked() {
            d.variables.push(Default::default());
        }
        ui.add_space(12.0);
        let w = d.workflow();
        let taken = d.saved_as.as_deref() != Some(w.name.as_str()) && !w.name.is_empty() && files.exists(&w.name);
        if taken {
            note(ui, "Another workflow already has this name.");
        }
        let mut done = false;
        across(ui, |ui| {
            let ready = !w.name.is_empty() && !w.steps.is_empty() && !taken;
            if ui.add_enabled_ui(ready, |ui| main_button(ui, "Save")).inner.clicked() {
                match files.save(&w) {
                    Ok(()) => {
                        // Saved under a new name: the old file would be a copy.
                        if let Some(old) = d.saved_as.as_deref().filter(|o| files.path(o) != files.path(&w.name)) {
                            let _ = files.delete(old);
                        }
                        done = true;
                    }
                    Err(e) => out.push(Do::Notice(f("It could not be saved: {}", &[&e]))),
                }
            }
            done |= button(ui, "Cancel").clicked();
        });
        if done {
            self.draft = None;
            self.list = None;
        }
    }
}

fn progress(ui: &mut Ui, r: &Runner) {
    section(ui, "Running");
    for (i, step) in r.workflow.steps.iter().enumerate() {
        let state = match r.outcomes.get(i) {
            Some(o) if o.skipped => t("skipped"),
            Some(o) if o.result.succeeded() => t("done"),
            Some(o) if o.result.timed_out => t("took too long"),
            Some(o) => format!("{} {}", t("failed with"), o.result.exit_code),
            None if i == r.step() => t("running"),
            None => t("waiting"),
        };
        across(ui, |ui| {
            let color = muted(ui);
            ui.label(egui::RichText::new(state).color(color).size(12.5));
            code(ui, &r.workflow.resolve(&step.command));
        });
    }
    separator(ui);
}

/// The workflow as a Bash script in the documents folder.
fn script(w: &Workflow) -> Do {
    let stem: String = w.name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let path = crate::export::free_path(&crate::desktop::documents(), &stem, "sh");
    match std::fs::write(&path, export(w, ScriptTarget::Bash)) {
        Ok(()) => Do::Notice(f("Saved as {}", &[&crate::desktop::short_path(&path.to_string_lossy())])),
        Err(e) => Do::Notice(f("It could not be saved: {}", &[&e.to_string()])),
    }
}

/// Used by tests and the first look at a folder.
pub fn folder(config: &Path) -> PathBuf {
    config.join("workflows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflows_are_kept_as_files_inside_their_folder() {
        let d = std::env::temp_dir().join(format!("ut-flows-{}", std::process::id()));
        let files = Files::new(folder(&d));
        assert!(files.all().is_empty());
        let w = Workflow::new("../../Büro: نقل").with_step(Step::new("a", "ls"));
        files.save(&w).unwrap();
        assert_eq!(std::fs::read_dir(folder(&d)).unwrap().count(), 1);
        assert_eq!(files.all(), std::slice::from_ref(&w));
        files.delete(&w.name).unwrap();
        assert!(files.all().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_draft_keeps_everything() {
        let w = Workflow::new("w")
            .with_variable("A", "1")
            .with_step(Step::new("make build", "make build").with_retry(3).continue_on_failure().with_timeout(Duration::from_secs(120)));
        assert_eq!(Draft::from(&w).workflow(), w);
    }
}
