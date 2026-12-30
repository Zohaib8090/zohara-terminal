//! What helps when the desktop won't start: what looks wrong, and commands
//! that look closer or repair it. Read only, like the rest of this crate:
//! a repair is a command line the user sees and runs.

use crate::{disks, has, read, services};
use std::path::{Path, PathBuf};

/// One thing to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub group: &'static str,
    pub name: String,
    pub command: String,
}

/// What looks wrong, worst first. Can take a few seconds on a computer
/// that isn't well.
pub fn findings() -> Vec<String> {
    let mut out = Vec::new();
    for d in disks().iter().filter(|d| d.percent() >= 95) {
        out.push(format!("The disk for {} is {}% full. A full disk alone can keep the desktop from starting.", d.folder, d.percent()));
    }
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    if has("pacman") && !release.trim().is_empty() && !Path::new("/usr/lib/modules").join(release.trim()).exists() {
        out.push("The kernel was updated since the computer started. Restart it first.".into());
    }
    if lock_left_behind() {
        out.push("An update was cut short, or is still running somewhere.".into());
    }
    if let Some(state) = read("systemctl", &["show", "display-manager", "--property=ActiveState,Id", "--value"]) {
        if state.lines().any(|l| l == "failed") {
            out.push("The sign-in screen tried to start and failed.".into());
        }
    }
    let failed: Vec<String> = services().unwrap_or_default().into_iter().filter(|s| s.failed).map(|s| s.name).collect();
    if !failed.is_empty() {
        out.push(format!("Services that failed: {}.", failed.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
    }
    out
}

const LOCK: &str = "/var/lib/pacman/db.lck";

fn lock_left_behind() -> bool {
    Path::new(LOCK).exists()
}

/// Everything on offer on this computer. `folder` is where the list for
/// undoing an update may be written.
pub fn items(folder: &Path) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut add = |group: &'static str, name: &str, command: String| out.push(Item { group, name: name.into(), command });
    if has("systemctl") {
        add("The desktop", "What happened to the sign-in screen", "systemctl status --no-pager --lines=30 display-manager".into());
        add("The desktop", "Start the sign-in screen again", "sudo systemctl restart display-manager".into());
    }
    if has("journalctl") {
        add("The desktop", "Errors since the computer started", "journalctl -b -p err -e".into());
        add("The desktop", "Errors from the time before", "journalctl -b -1 -p err -e".into());
    }
    if let Some(command) = plasma_aside(&crate_home()) {
        add("The desktop", "Put Plasma's layout and window settings aside", command);
    }
    if has("pacman") {
        add("Updates", "Finish an update that was cut short", "sudo pacman -Syu".into());
        if lock_left_behind() && read("pgrep", &["-x", "pacman"]).is_none_or(|t| t.trim().is_empty()) {
            add("Updates", "Remove the lock an update left behind", format!("sudo rm {LOCK}"));
        }
        let log = std::fs::read_to_string("/var/log/pacman.log").unwrap_or_default();
        let last = last_update(&log);
        if !last.is_empty() {
            let cache = std::fs::read_dir("/var/cache/pacman/pkg").into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
            // Going back halfway breaks more than it mends.
            if let Some(command) = old_packages(&last, &cache).and_then(|files| undo(&files, folder)) {
                add("Updates", &format!("Undo the last update ({} packages)", last.len()), command);
            }
        }
        add("Disk", "Delete old downloaded packages", "sudo pacman -Sc".into());
    }
    if has("mkinitcpio") {
        add("Starting up", "Build the start-up images again", "sudo mkinitcpio -P".into());
    }
    if has("grub-mkconfig") && Path::new("/boot/grub/grub.cfg").exists() {
        add("Starting up", "Write the start menu again", "sudo grub-mkconfig -o /boot/grub/grub.cfg".into());
    }
    if has("snapper") {
        add("Snapshots", "List them", "sudo snapper list".into());
        // The number is for the user to add.
        add("Snapshots", "Go back to one (add its number)", "sudo snapper rollback".into());
    } else if has("timeshift") {
        add("Snapshots", "Choose one to go back to", "sudo timeshift --restore".into());
    }
    add("Disk", "How full the disks are", "df -h".into());
    add("Disk", "What takes the space", "sudo du -xh --max-depth=2 / | sort -h | tail -n 30".into());
    if has("journalctl") {
        add("Disk", "Keep only 200 MB of old logs", "sudo journalctl --vacuum-size=200M".into());
    }
    if has("lsblk") {
        add("Disk", "Every drive and its parts", "lsblk -f".into());
    }
    if has("nmtui") {
        add("Network", "Connect to Wi-Fi", "nmtui".into());
    }
    if has("systemctl") {
        add("Network", "Start the network again", "sudo systemctl restart NetworkManager".into());
    }
    add("Network", "Is the internet there?", "ping -c 3 archlinux.org".into());
    if has("lspci") {
        add("Hardware", "Graphics and its driver", "lspci -k -d ::03xx".into());
    }
    add("Hardware", "What the kernel complains about", "sudo dmesg --level=err,warn | tail -n 40".into());
    add("Hardware", "Memory", "free -h".into());
    if has("wpctl") {
        add("Hardware", "Sound", "wpctl status".into());
    }
    if has("systemctl") {
        add("Done", "Restart the computer", "systemctl reboot".into());
    }
    // SAFETY: geteuid can't fail.
    if unsafe { libc::geteuid() } == 0 {
        out.iter_mut().for_each(|i| i.command = i.command.replace("sudo ", ""));
    }
    // One heading per group.
    let mut order: Vec<&str> = Vec::new();
    for i in &out {
        if !order.contains(&i.group) {
            order.push(i.group);
        }
    }
    out.sort_by_key(|i| order.iter().position(|g| *g == i.group));
    out
}

fn crate_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

/// Move the files that most often keep Plasma from starting out of the way,
/// where they can be fetched back from.
fn plasma_aside(home: &Path) -> Option<String> {
    let files = ["plasma-org.kde.plasma.desktop-appletsrc", "plasmashellrc", "kwinrc", "kwinoutputconfig.json", "plasmarc"];
    let there: Vec<String> = files.iter().filter(|f| home.join(".config").join(f).is_file()).map(|f| format!("~/.config/{f}")).collect();
    // -n: an earlier copy isn't written over.
    (!there.is_empty()).then(|| format!("mkdir -p ~/plasma-settings-aside && mv -nv {} ~/plasma-settings-aside/", there.join(" ")))
}

/// Name and earlier version of each package the last update changed.
fn last_update(log: &str) -> Vec<(String, String)> {
    let mut last = Vec::new();
    let mut now = Vec::new();
    for line in log.lines() {
        let Some((_, text)) = line.split_once("[ALPM] ") else { continue };
        if text == "transaction started" {
            now.clear();
        } else if text == "transaction completed" {
            if !now.is_empty() {
                last = std::mem::take(&mut now);
            }
        } else if let Some((name, versions)) = text.strip_prefix("upgraded ").and_then(|t| t.split_once(" (")) {
            if let Some((old, _)) = versions.split_once(" -> ") {
                now.push((name.to_string(), old.to_string()));
            }
        }
    }
    last
}

/// The downloaded files of those versions, if every one is still there.
fn old_packages(packages: &[(String, String)], cache: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let find = |(name, version): &(String, String)| {
        let start = format!("{name}-{version}-");
        cache
            .iter()
            .find(|p| {
                let file = p.file_name().and_then(|f| f.to_str()).unwrap_or_default();
                file.strip_prefix(&start).and_then(|rest| rest.split_once(".pkg.tar.")).is_some_and(|(arch, kind)| !arch.contains('-') && !kind.contains('.') && !kind.is_empty())
            })
            .cloned()
    };
    packages.iter().map(find).collect()
}

/// An update can be hundreds of packages, so their names go into a file.
fn undo(files: &[PathBuf], folder: &Path) -> Option<String> {
    let list = folder.join("undo-last-update");
    let text: Option<Vec<&str>> = files.iter().map(|f| f.to_str().filter(|f| !f.contains('\n'))).collect();
    std::fs::create_dir_all(folder).ok()?;
    std::fs::write(&list, text?.join("\n") + "\n").ok()?;
    let path = list.to_str().filter(|p| p.chars().all(|c| c.is_alphanumeric() || "/._-".contains(c)))?;
    Some(format!("sudo pacman -U - < {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
[2026-12-28T10:00:00+0500] [ALPM] transaction started
[2026-12-28T10:00:01+0500] [ALPM] upgraded mesa (1:25.1.0-1 -> 1:25.2.0-1)
[2026-12-28T10:00:02+0500] [ALPM] transaction completed
[2026-12-30T10:00:00+0500] [PACMAN] Running 'pacman -Syu'
[2026-12-30T10:00:00+0500] [ALPM] transaction started
[2026-12-30T10:00:01+0500] [ALPM] upgraded kwin (6.5.0-1 -> 6.5.1-1)
[2026-12-30T10:00:01+0500] [ALPM] upgraded kwin-x11 (6.5.0-1 -> 6.5.1-1)
[2026-12-30T10:00:01+0500] [ALPM] installed foo (1-1)
[2026-12-30T10:00:02+0500] [ALPM] transaction completed
[2026-12-30T11:00:00+0500] [ALPM] transaction started
[2026-12-30T11:00:01+0500] [ALPM] installed bar (1-1)
[2026-12-30T11:00:02+0500] [ALPM] transaction completed
[2026-12-30T12:00:00+0500] [ALPM] transaction started
[2026-12-30T12:00:01+0500] [ALPM] upgraded bar (1-1 -> 2-1)
";

    #[test]
    fn the_last_finished_update_is_found_and_undone_only_whole() {
        let last = last_update(LOG);
        assert_eq!(last, [("kwin".into(), "6.5.0-1".into()), ("kwin-x11".into(), "6.5.0-1".into())]);
        let file = |n: &str| PathBuf::from("/var/cache/pacman/pkg").join(n);
        let mut cache = vec![file("kwin-6.5.0-1-x86_64.pkg.tar.zst.sig"), file("kwin-6.5.0-1-x86_64.pkg.tar.zst"), file("kwin-6.5.1-1-x86_64.pkg.tar.zst")];
        assert_eq!(old_packages(&last, &cache), None);
        cache.push(file("kwin-x11-6.5.0-1-x86_64.pkg.tar.zst"));
        let files = old_packages(&last, &cache).unwrap();
        assert_eq!(files, [cache[1].clone(), cache[3].clone()]);
        let folder = std::env::temp_dir().join(format!("ut-undo-{}", std::process::id()));
        let command = undo(&files, &folder).unwrap();
        assert_eq!(command, format!("sudo pacman -U - < {}/undo-last-update", folder.display()));
        assert_eq!(std::fs::read_to_string(folder.join("undo-last-update")).unwrap().lines().count(), 2);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(undo(&files, Path::new("/tmp/a; b")), None);
        let _ = std::fs::remove_dir("/tmp/a; b");
    }

    #[test]
    fn plasma_settings_are_moved_only_where_there_are_some() {
        let home = std::env::temp_dir().join(format!("ut-aside-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".config")).unwrap();
        assert_eq!(plasma_aside(&home), None);
        std::fs::write(home.join(".config/kwinrc"), "x").unwrap();
        let command = plasma_aside(&home).unwrap();
        for _ in 0..2 {
            std::process::Command::new("sh").arg("-c").arg(&command).env("HOME", &home).output().unwrap();
        }
        assert!(home.join("plasma-settings-aside/kwinrc").exists() && !home.join(".config/kwinrc").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn each_group_stands_together_and_every_command_is_one_line() {
        let folder = std::env::temp_dir();
        let items = items(&folder);
        let mut groups: Vec<_> = items.iter().map(|i| i.group).collect();
        groups.dedup();
        let count = groups.len();
        groups.sort();
        groups.dedup();
        assert_eq!(groups.len(), count);
        assert!(items.len() >= 6 && items.iter().all(|i| !i.command.contains('\n')));
        findings();
    }
}
