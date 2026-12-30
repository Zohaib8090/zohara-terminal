use super::Do;
use crate::lang::{raw, t};
use crate::widgets::*;
use egui::Ui;
use ut_plugin_ai::AiAssistant;
use ut_safety::PrivilegeContext;

/// Everyday tasks: what it's for, and a command to try. None of them
/// changes anything the user already has.
const TASKS: &[(&str, &[(&str, &str)])] = &[
    ("Looking around", &[("Which folder am I in?", "pwd"), ("What is in this folder?", "ls -lh"), ("Go into a folder", "cd Documents"), ("Go back out of it", "cd ..")]),
    ("Files", &[("Make a folder", "mkdir practice"), ("Make a copy", "cp notes.txt notes-copy.txt"), ("Read a long file", "less /etc/os-release"), ("Find a file by its name", "find . -name '*.pdf'")]),
    ("Finding things out", &[("How full are the disks?", "df -h /"), ("What makes the computer busy?", "top"), ("Which folders are biggest?", "du -sh * | sort -h"), ("How does a command work?", "man ls")]),
];

#[derive(Default)]
pub struct Learn {
    command: String,
}

impl Learn {
    pub fn explain(&mut self, command: &str) {
        self.command = command.to_string();
    }

    pub fn show(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        section(ui, "What does this command do?");
        ui.add(egui::TextEdit::singleline(&mut self.command).font(egui::TextStyle::Monospace).hint_text("tar -xf archive.tar").desired_width(ui.available_width() - 12.0));
        let command = self.command.trim();
        if !command.is_empty() {
            match AiAssistant::new(PrivilegeContext::local_normal_user()).explain_command(command) {
                Some(text) => {
                    let color = ui.visuals().widgets.noninteractive.fg_stroke.color;
                    for line in text.replace(" — ", ": ").lines() {
                        ui.add(egui::Label::new(egui::RichText::new(line).color(color)).wrap());
                    }
                }
                None => note(ui, "This one isn't in the built-in list. Its manual may help."),
            }
            let program = command.split_whitespace().find(|w| *w != "sudo").unwrap_or("");
            if ut_plugin_ssh::is_safe_word(program) && action(ui, "Open its manual").clicked() {
                out.push(Do::Run(format!("man {program}")));
            }
        }
        for (group, tasks) in TASKS {
            section(ui, group);
            for (what, command) in *tasks {
                separator(ui);
                let color = ui.visuals().widgets.noninteractive.fg_stroke.color;
                paragraph(ui, raw(what), color, 14.0);
                across(ui, |ui| {
                    if action(ui, "Try").on_hover_text(t("Puts it on the command line. Press Enter to run it.")).clicked() {
                        out.push(Do::Type(command.to_string()));
                    }
                    if code(ui, command).clicked() {
                        self.command = command.to_string();
                    }
                });
            }
        }
        section(ui, "Good to know");
        for tip in [
            "Tab finishes a name you started typing.",
            "The up arrow brings back earlier commands.",
            "Ctrl+C stops a command that takes too long.",
            "Commands that could destroy something ask before they run.",
        ] {
            note(ui, tip);
        }
    }
}
