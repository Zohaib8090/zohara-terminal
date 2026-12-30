//! A real compiled and signed plugin, driven through the app and through
//! the program that fences it in.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ut_input::{Key, Modifiers};
use ut_plugin_api::PluginAction;
use ut_plugin_loader::FencedPlugin;
use ut_plugin_signing::{hash_artifact, Keyring, Manifest, PluginKeypair, SignedManifest};
use ut_tui::App;

const HOST: &str = env!("CARGO_BIN_EXE_ut-tui");

/// Build the fixture and sign it.
fn fixture() -> (PathBuf, SignedManifest, String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let out = std::process::Command::new(env!("CARGO")).args(["build", "-p", "ut-plugin-loader-fixture", "--lib"]).current_dir(root).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let library = Path::new(HOST).ancestors().map(|d| d.join("libut_plugin_loader_fixture.so")).find(|p| p.exists());
    let library = library.unwrap_or_else(|| root.join("target/debug/libut_plugin_loader_fixture.so"));
    let keys = PluginKeypair::generate();
    let signed = keys.sign(Manifest {
        id: "echo-fixture".into(),
        name: "Echo Fixture".into(),
        version: "1.0.0".into(),
        author: "test".into(),
        requested_capabilities: vec!["read_output".into(), "read_commands".into()],
        artifact_sha256: hash_artifact(&std::fs::read(&library).unwrap()),
    });
    (library, signed, keys.public_key_hex())
}

fn start() -> FencedPlugin {
    let (library, signed, key) = fixture();
    let mut keyring = Keyring::new();
    keyring.trust(&key, "test").unwrap();
    FencedPlugin::start(&library, &signed, &keyring, Path::new(HOST)).unwrap()
}

/// The next answer, or why there won't be one.
fn answer(plugin: &mut FencedPlugin) -> Result<PluginAction, String> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        if let Some(action) = plugin.answers()?.into_iter().next() {
            return Ok(action);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no answer");
}

#[test]
fn a_plugin_can_do_nothing_but_answer() {
    let mut plugin = start();
    assert_eq!(plugin.id(), "echo-fixture");
    plugin.on_command("break out");
    assert_eq!(answer(&mut plugin), Ok(PluginAction::ShowMessage("worked: [\"thread\", \"clock\"]".into())));
}

#[test]
fn a_plugin_that_hangs_or_ends_is_let_go() {
    let mut plugin = start();
    plugin.on_command("hang");
    assert!(answer(&mut plugin).unwrap_err().contains("didn't answer"));
    assert!(plugin.has_ended());
    let mut plugin = start();
    plugin.on_command("leave");
    assert!(answer(&mut plugin).unwrap_err().contains("has stopped"));
}

#[test]
fn a_program_that_is_no_host_is_not_waited_for() {
    let (library, signed, key) = fixture();
    let mut keyring = Keyring::new();
    keyring.trust(&key, "test").unwrap();
    assert!(FencedPlugin::start(&library, &signed, &keyring, Path::new("/bin/true")).is_err());
}

#[test]
fn a_loaded_plugin_sees_commands_and_output_in_the_app() {
    let (library, signed, key) = fixture();
    let folder = std::env::temp_dir().join(format!("ut-tui-plugin-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(&library, folder.join("echofix.so")).unwrap();
    std::fs::write(folder.join("echofix.manifest.json"), serde_json::to_vec(&signed).unwrap()).unwrap();
    let mut app = App::new(80, 24).unwrap();
    app.plugin_host = HOST.into();
    assert_eq!(app.load_plugins_from_dir(&folder), 0, "nobody trusts this publisher yet");
    app.trust_plugin_publisher(&key, "test");
    assert_eq!(app.load_plugins_from_dir(&folder), 1);
    std::fs::remove_dir_all(&folder).unwrap();
    for c in "deploy".chars() {
        app.handle_key(Key::Char(c), Modifiers::none());
    }
    app.handle_key(Key::Enter, Modifiers::none());
    let start = Instant::now();
    let has = |app: &App, what: &str| app.plugin_messages.iter().any(|m| m.starts_with(what));
    while start.elapsed() < Duration::from_secs(5) && !(has(&app, "plugin suggests (not run): echo: deploy") && has(&app, "saw output: ")) {
        app.pump_all();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(has(&app, "plugin suggests (not run): echo: deploy") && has(&app, "saw output: "), "{:?}", app.plugin_messages);
}
