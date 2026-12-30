//! Small things done through the desktop: opening links, notifications,
//! clearing the clipboard, finding folders and the Git branch.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn quiet(program: &str, args: &[&str]) -> Command {
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

/// Run something without waiting for it, and without leaving a zombie.
fn launch(mut command: Command) -> bool {
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

/// Open a web address, file or folder with the desktop's own program.
/// Only these kinds: a link in some program's output must not be able to
/// start anything else.
pub fn open(target: &str) -> bool {
    let web = ["https://", "http://", "mailto:"].iter().any(|p| target.starts_with(p));
    (web || Path::new(target).is_absolute()) && launch(quiet("xdg-open", &[target]))
}

/// Shows notifications through the desktop.
pub struct Desktop;

impl ut_notify::Sink for Desktop {
    fn deliver(&mut self, n: &ut_notify::Notification) {
        let urgency = if n.kind == ut_notify::Kind::CommandFailed { "critical" } else { "normal" };
        // The text is shown as is: "<" would otherwise start markup.
        let body = n.body.replace('&', "&amp;").replace('<', "&lt;");
        let expire = "8000";
        launch(quiet("notify-send", &["-a", "Zohara Terminal", "-i", "utilities-terminal", "-u", urgency, "-t", expire, "--", &n.title, &body]));
    }
}

/// The desktop's bell sound.
pub fn ring() {
    launch(quiet("canberra-gtk-play", &["-i", "bell"]));
}

/// Give selected text to the middle mouse button's clipboard, where a tool
/// for it is installed.
pub fn set_selection(text: String) {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let (program, args): (&str, &[&str]) = if wayland { ("wl-copy", &["-p"]) } else { ("xclip", &["-i", "-selection", "primary"]) };
    let Ok(mut child) = Command::new(program).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return };
    std::thread::spawn(move || {
        use std::io::Write;
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(text.as_bytes());
        }
        let _ = child.wait();
    });
}

/// Empty the clipboard after `seconds` if it still holds `text`. Without a
/// tool to look at the clipboard nothing is touched, since something newer
/// could be in it. Returns whether such a tool is there.
pub fn clear_clipboard_later(text: String, seconds: u32) -> bool {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    type Tool = (&'static str, &'static [&'static str]);
    let (read, clear): (Tool, Tool) = if wayland && ut_system::has("wl-paste") {
        (("wl-paste", &["-n"]), ("wl-copy", &["--clear"]))
    } else if ut_system::has("xclip") {
        (("xclip", &["-o", "-selection", "clipboard"]), ("xclip", &["-i", "-selection", "clipboard", "/dev/null"]))
    } else {
        return false;
    };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(u64::from(seconds)));
        let now = Command::new(read.0).args(read.1).stdin(Stdio::null()).stderr(Stdio::null()).output();
        if now.is_ok_and(|o| o.stdout == text.as_bytes()) {
            let _ = quiet(clear.0, clear.1).status();
        }
    });
    true
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

fn base(variable: &str, fallback: &str) -> PathBuf {
    let own = std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
    own.unwrap_or_else(|| home().join(fallback)).join("zohara/terminal")
}

/// Where the app keeps the history and saved tabs.
pub fn data_dir() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share")
}

/// Where the settings, themes, workflows and plugins are.
pub fn config_dir() -> PathBuf {
    base("XDG_CONFIG_HOME", ".config")
}

/// The user's documents folder, or home.
pub fn documents() -> PathBuf {
    let own = ut_system::read("xdg-user-dir", &["DOCUMENTS"]).map(|p| PathBuf::from(p.trim()));
    own.into_iter().chain([home().join("Documents")]).find(|p| p.is_absolute() && p.is_dir()).unwrap_or_else(home)
}

/// "~/x" for a folder inside home.
pub fn short_path(path: &str) -> String {
    let home = home();
    match Path::new(path).strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.to_string(),
    }
}

/// The Git branch of a folder, read from the repository's own files (no
/// Git program is started, and none of its hooks or settings run).
pub fn git_branch(folder: &Path) -> Option<String> {
    let dot = folder.ancestors().map(|d| d.join(".git")).find(|g| g.exists())?;
    let dir = if dot.is_file() {
        // A worktree or submodule points at its real place.
        let text = std::fs::read_to_string(&dot).ok()?;
        dot.parent()?.join(text.strip_prefix("gitdir:")?.trim())
    } else {
        dot
    };
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_string(),
        None => head.get(..7)?.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_and_files_are_opened() {
        for bad in ["javascript:alert(1)", "relative/file", "ssh://x", "file", "-x", "https:/x"] {
            assert!(!open(bad), "{bad}");
        }
    }

    #[test]
    fn the_branch_is_read_from_the_repository() {
        let d = std::env::temp_dir().join(format!("ut-branch-{}", std::process::id()));
        std::fs::create_dir_all(d.join("r/.git")).unwrap();
        std::fs::create_dir_all(d.join("r/src/deep")).unwrap();
        std::fs::write(d.join("r/.git/HEAD"), "ref: refs/heads/fixes/one\n").unwrap();
        assert_eq!(git_branch(&d.join("r/src/deep")).as_deref(), Some("fixes/one"));
        std::fs::write(d.join("r/.git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(&d.join("r")).as_deref(), Some("0123456"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
