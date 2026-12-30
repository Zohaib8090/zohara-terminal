//! The text version's settings and history, on real files. One test, since
//! where the files are comes from the environment.

use ut_input::Key;
use ut_tui::panel::{self, After};
use ut_tui::App;

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        app.panel_key(Key::Char(c));
    }
}

#[test]
fn settings_and_history_are_kept_on_disk() {
    let home = std::env::temp_dir().join(format!("ut-tui-panel-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("XDG_CONFIG_HOME", home.join("c"));
    std::env::set_var("XDG_DATA_HOME", home.join("d"));
    let config = ut_profile::config_path();
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "[profiles.default]\ntheme = \"ink\"\n").unwrap();

    let mut app = App::new(80, 24).unwrap();
    assert_eq!(panel::begin(&mut app, &Default::default()), None);
    app.panel = Some(panel::settings());
    // The folder is typed; escape leaves the old one.
    app.panel_key(Key::Down);
    app.panel_key(Key::Enter);
    type_text(&mut app, "/tmp");
    assert_eq!(app.panel_key(Key::Enter), After::Settings);
    app.panel_key(Key::Down);
    app.panel_key(Key::Down);
    app.panel_key(Key::Down);
    assert_eq!(app.panel_key(Key::Right), After::Settings);
    assert_eq!(app.options.threshold, ut_safety::Risk::High);
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.contains("theme = \"ink\"") && text.contains("/tmp") && text.contains("high"), "{text}");
    app.panel_key(Key::Escape);
    assert!(app.panel.is_none());

    let history = app.history.as_mut().unwrap();
    for command in ["echo one", "make all", "echo two"] {
        history.add(ut_history::HistoryEntry::now(command, "/", "default")).unwrap();
    }
    assert_eq!(panel::found(&app, "ECHO").len(), 2);
    app.panel = Some(panel::history(&app));
    type_text(&mut app, "make");
    app.panel_key(Key::Tab);
    app.panel_key(Key::Delete);
    assert!(panel::found(&app, "make").is_empty());
    app.history.as_mut().unwrap().encrypt("a password").unwrap();

    // The next start finds it locked.
    let mut app = App::new(80, 24).unwrap();
    assert!(panel::begin(&mut app, &Default::default()).unwrap().contains("locked"));
    app.panel = Some(panel::history(&app));
    type_text(&mut app, "wrong");
    app.panel_key(Key::Enter);
    assert!(app.history.is_none());
    type_text(&mut app, "a password");
    app.panel_key(Key::Enter);
    assert_eq!(panel::found(&app, "").len(), 2);
    std::fs::remove_dir_all(&home).unwrap();
}
