//! `ut-gui`: opens Zohara Terminal's window. What happens inside is in the
//! library (`ut_gui::window`).

use std::path::PathBuf;
use ut_gui::window::{Demo, GuiApp, Window};

const HELP: &str = "Zohara Terminal

    ut-gui [--folder FOLDER] [--safe]

    --folder FOLDER   start there
    --safe            start with default settings, no plugins and no
                      history, when the terminal won't start otherwise

For checking the window without a person (see window/demo.rs):
    --demo STEP       do this step; can be given many times
    --picture FILE    then save a picture of the window and end";

fn main() -> eframe::Result<()> {
    let mut folder = None;
    let mut safe = false;
    let mut steps = Vec::new();
    let mut picture = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--folder" => folder = args.next(),
            "--safe" => safe = true,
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
    let folder = folder.and_then(|f| std::fs::canonicalize(f).ok()).map(|f| f.to_string_lossy().into_owned());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([420.0, 260.0])
            .with_title("Zohara Terminal")
            // Lets the desktop match the window to its menu entry and icon.
            .with_app_id("zohara-terminal")
            // On X11 the window brings its own; Wayland takes the menu entry's.
            .with_icon(icon())
            .with_decorations(false)
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native(
        "Zohara Terminal",
        options,
        Box::new(move |cc| match GuiApp::new(Demo::new(steps, picture), safe, folder) {
            Ok(app) => Ok(Box::new(Window::new(app, &cc.egui_ctx))),
            Err(e) => {
                eprintln!("Zohara Terminal could not start a shell: {e}\nTry: ut-gui --safe");
                Err(e.into())
            }
        }),
    )
}

/// Zohara Terminal's icon, drawn from `data/icons/scalable/apps`.
fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_has_its_own_icon_and_the_package_installs_the_same_one() {
        let icon = super::icon();
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (128, 128, 128 * 128 * 4));
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");
        let read = |p: &str| std::fs::read_to_string(format!("{root}/{p}")).unwrap();
        assert!(read("packaging/zohara-terminal.desktop").contains("\nIcon=zohara-terminal\n"));
        let file = "data/icons/scalable/apps/zohara-terminal.svg";
        assert!(read("PKGBUILD").contains(file) && read(file).contains("<svg "));
    }
}
