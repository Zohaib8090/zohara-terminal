use crate::lang::raw;
use crate::widgets::*;
use egui::Ui;

/// Every shortcut the window has. `window/keys.rs` acts on them; a test
/// there makes sure the two agree on the count.
pub const KEYS: &[(&str, &[(&str, &str)])] = &[
    (
        "Tabs",
        &[
            ("New tab", "Ctrl+Shift+T"),
            ("Close tab", "Ctrl+Shift+W"),
            ("Open the closed tab again", "Ctrl+Shift+U"),
            ("Next tab", "Ctrl+Tab"),
            ("Previous tab", "Ctrl+Shift+Tab"),
            ("Tab 1 to 9", "Alt+1 … 9"),
            ("New window", "Ctrl+Shift+N"),
        ],
    ),
    (
        "Split panes",
        &[
            ("Split to the right", "Ctrl+Shift+D"),
            ("Split below", "Ctrl+Shift+E"),
            ("Go to a neighbour", "Ctrl+Shift+Arrows"),
            ("Make it larger or smaller", "Ctrl+Alt+Arrows"),
            ("Show only this one", "Ctrl+Shift+Enter"),
            ("Close this one", "Ctrl+Shift+Q"),
        ],
    ),
    (
        "Text",
        &[
            ("Copy", "Ctrl+Shift+C"),
            ("Paste", "Ctrl+Shift+V"),
            ("Select everything", "Ctrl+Shift+A"),
            ("Search", "Ctrl+Shift+F"),
            ("Scroll", "Shift+Page Up / Down"),
            ("Previous or next command", "Ctrl+Shift+Page Up / Down"),
            ("Open a link", "Ctrl+click"),
            ("Larger, smaller, normal text", "Ctrl + / - / 0"),
        ],
    ),
    (
        "Window",
        &[
            ("Do anything by name", "Ctrl+Shift+P"),
            ("Command history", "Ctrl+Shift+H"),
            ("Settings", "Ctrl+,"),
            ("Full screen", "F11"),
        ],
    ),
];

pub fn show(ui: &mut Ui) {
    for (group, keys) in KEYS {
        section(ui, group);
        for (what, key) in *keys {
            across(ui, |ui| {
                let color = muted(ui);
                ui.add_sized([170.0, 20.0], egui::Label::new(egui::RichText::new(*key).monospace().size(12.5).color(color)).truncate());
                ui.label(crate::lang::shown(raw(what)));
            });
        }
    }
}
