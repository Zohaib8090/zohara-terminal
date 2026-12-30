//! `ut-gui`: opens Zohara Terminal's window. What happens inside is in the
//! library (`ut_gui::window`).

use std::path::PathBuf;
use ut_gui::outside::DropDown;
use ut_gui::window::{Demo, GuiApp, Window};

const HELP: &str = "Zohara Terminal

    ut-gui [--folder FOLDER] [--safe] [--drop-down]

    --folder FOLDER   start there
    --safe            start with default settings, no plugins and no
                      history, when the terminal won't start otherwise
    --drop-down       a window at the top of the screen that stays: starting
                      this again shows or hides it, so put it on a key

For checking the window without a person (see window/demo.rs):
    --demo STEP       do this step; can be given many times
    --picture FILE    then save a picture of the window and end";

fn main() -> eframe::Result<()> {
    ut_plugin_loader::host_if_asked();
    let mut folder = None;
    let mut safe = false;
    let mut drop_down = false;
    let mut steps = Vec::new();
    let mut picture = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--folder" => folder = args.next(),
            "--safe" => safe = true,
            "--drop-down" => drop_down = true,
            "--demo" => steps.extend(args.next()),
            "--picture" => picture = args.next().map(PathBuf::from),
            "--version" => {
                println!("Zohara Terminal {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            other if !other.starts_with('-') && std::path::Path::new(other).is_dir() => folder = Some(other.to_string()),
            other => {
                eprintln!("ut-gui: unknown argument {other}\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }
    let mut listener = None;
    if drop_down {
        if !ut_gui::outside::can_return() {
            eprintln!("ut-gui: this desktop gives a window no way to place itself or come back, so this opens an ordinary one.");
        } else {
            match ut_gui::outside::drop_down() {
                Ok(DropDown::Called) => return Ok(()),
                Ok(DropDown::First(l)) => listener = Some(l),
                Err(e) => eprintln!("ut-gui: no drop-down window: {e}"),
            }
        }
    }
    let folder = folder.and_then(|f| std::fs::canonicalize(f).ok()).map(|f| f.to_string_lossy().into_owned());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([420.0, 260.0])
            .with_title("Zohara Terminal")
            // Lets the desktop match the window to its menu entry and icon.
            .with_app_id("zohara-terminal")
            .with_decorations(false)
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native(
        "Zohara Terminal",
        options,
        Box::new(move |cc| match GuiApp::new(Demo::new(steps, picture), safe, folder) {
            Ok(app) => Ok(Box::new(Window::new(app, listener, &cc.egui_ctx))),
            Err(e) => {
                eprintln!("Zohara Terminal could not start a shell: {e}\nTry: ut-gui --safe");
                Err(e.into())
            }
        }),
    )
}
