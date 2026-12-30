//! `ut-system`: what the System and Packages pages show.
//!
//! Everything here only **reads**. A change (restart a service, install a
//! package, take a snapshot) is returned as a command line, which the app
//! types into the terminal through the usual check. The user sees exactly
//! what runs, `sudo` asks for the password in the terminal as always, and
//! this crate never holds any privilege.
//!
//! Parsing is kept apart from running the programs, so it's tested against
//! their real output without needing them installed.

pub mod packages;
pub mod recovery;
pub mod report;

use std::process::{Command, Stdio};

/// Run a program without a shell and give back its output if it worked.
/// The language is fixed, since the output is parsed.
pub fn read(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.success() || !text.is_empty()).then_some(text)
}

/// Is a program installed?
pub fn has(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|d| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(d.join(program)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

// ---- The computer ----------------------------------------------------------

/// Name and value lines about the machine.
pub fn computer() -> Vec<(&'static str, String)> {
    let file = |p: &str| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut out = Vec::new();
    let mut add = |name, value: Option<String>| {
        if let Some(v) = value {
            out.push((name, v));
        }
    };
    add("System", file("/etc/os-release").and_then(|t| os_name(&t)));
    add("Kernel", file("/proc/sys/kernel/osrelease"));
    let vendor = file("/sys/class/dmi/id/sys_vendor");
    add("Computer", file("/sys/class/dmi/id/product_name").map(|n| vendor.map(|v| format!("{v} {n}")).unwrap_or(n)));
    add("Processor", file("/proc/cpuinfo").and_then(|t| processor(&t)));
    add("Memory", file("/proc/meminfo").and_then(|t| memory(&t)));
    let graphics = read("lspci", &[]).map(|t| graphics(&t).join(", ")).filter(|g| !g.is_empty());
    add("Graphics", graphics);
    add("Running for", file("/proc/uptime").and_then(|t| t.split('.').next()?.parse().ok()).map(duration));
    out
}

fn os_name(text: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string())
}

fn processor(text: &str) -> Option<String> {
    let name = text.lines().find(|l| l.starts_with("model name"))?.split_once(':')?.1.trim();
    let threads = text.lines().filter(|l| l.starts_with("processor")).count();
    Some(format!("{name}, {threads} threads"))
}

fn memory(text: &str) -> Option<String> {
    let kib = |name: &str| text.lines().find(|l| l.starts_with(name))?.split_whitespace().nth(1)?.parse::<u64>().ok();
    let (total, free) = (kib("MemTotal:")?, kib("MemAvailable:")?);
    Some(format!("{} of {} in use", size((total - free.min(total)) * 1024), size(total * 1024)))
}

fn graphics(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| ["VGA compatible controller: ", "3D controller: ", "Display controller: "].iter().any(|k| l.contains(k)))
        .filter_map(|l| l.split_once(": "))
        .map(|(_, name)| name.split(" (rev").next().unwrap_or(name).to_string())
        .collect()
}

/// Bytes for people: "1.4 GB" the way disks are sold.
pub fn size(bytes: u64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 999.5 && u + 1 < units.len() {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 || v >= 100.0 {
        format!("{v:.0} {}", units[u])
    } else {
        format!("{v:.1} {}", units[u])
    }
}

/// Seconds for people: "2 d 3 h", "4 min 5 s".
pub fn duration(seconds: u64) -> String {
    let (d, h, m, s) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s} s"),
        (0, 0, _) => format!("{m} min {s} s"),
        (0, _, _) => format!("{h} h {m} min"),
        _ => format!("{d} d {h} h"),
    }
}

// ---- Disks -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub device: String,
    pub kind: String,
    pub total: u64,
    pub used: u64,
    pub folder: String,
}

impl Disk {
    pub fn percent(&self) -> u8 {
        (self.used * 100).checked_div(self.total).unwrap_or(0).min(100) as u8
    }
}

pub fn disks() -> Vec<Disk> {
    read("df", &["-B1", "--output=source,fstype,size,used,target"]).map(|t| parse_disks(&t)).unwrap_or_default()
}

fn parse_disks(text: &str) -> Vec<Disk> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let mut rest = l;
            let mut next = || {
                rest = rest.trim_start();
                let (word, r) = rest.split_at(rest.find(' ').unwrap_or(rest.len()));
                rest = r;
                word.to_string()
            };
            let (device, kind, total, used) = (next(), next(), next(), next());
            Some(Disk { device, kind, total: total.parse().ok()?, used: used.parse().ok()?, folder: rest.trim().to_string() })
        })
        // Only real disks; btrfs lists one disk once per subvolume.
        .filter(|d| (d.device.starts_with("/dev/") && !d.device.starts_with("/dev/loop")) || d.folder == "/")
        .filter(|d| seen.insert(d.device.clone()))
        .collect()
}

// ---- Services ------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub state: String,
    pub description: String,
    pub failed: bool,
}

pub fn services() -> Option<Vec<Service>> {
    read("systemctl", &["list-units", "--type=service", "--all", "--no-legend", "--plain", "--no-pager"]).map(|t| parse_services(&t))
}

fn parse_services(text: &str) -> Vec<Service> {
    let mut out: Vec<Service> = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (name, load, active, sub) = (w.next()?, w.next()?, w.next()?, w.next()?);
            (load == "loaded" && name.ends_with(".service")).then(|| Service {
                name: name.trim_end_matches(".service").to_string(),
                state: sub.to_string(),
                description: w.collect::<Vec<_>>().join(" "),
                failed: active == "failed",
            })
        })
        .collect();
    out.sort_by_key(|s| (!s.failed, s.state != "running", s.name.clone()));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Status,
    Log,
}

/// The command for doing `action` to a service; `None` if the name isn't
/// one systemd would accept (it ends up in a command line).
pub fn service_command(name: &str, action: ServiceAction) -> Option<String> {
    let ok = !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || ":-_.@".contains(c));
    ok.then(|| match action {
        ServiceAction::Start => format!("sudo systemctl start {name}"),
        ServiceAction::Stop => format!("sudo systemctl stop {name}"),
        ServiceAction::Restart => format!("sudo systemctl restart {name}"),
        ServiceAction::Status => format!("systemctl status {name}"),
        ServiceAction::Log => format!("journalctl -b -u {name} -n 200"),
    })
}

/// The latest errors since the computer started.
pub fn errors(count: usize) -> Option<Vec<String>> {
    let n = count.to_string();
    let text = read("journalctl", &["-b", "-p", "err", "-n", &n, "--no-pager", "-o", "short-iso"])?;
    Some(text.lines().filter(|l| !l.starts_with("--") && !l.trim().is_empty()).map(ut_secrets::redact).collect())
}

// ---- Firewall and snapshots ------------------------------------------------------

/// The firewall in use, with commands for looking at and switching it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firewall {
    pub name: &'static str,
    pub active: bool,
    pub commands: Vec<(&'static str, String)>,
}

pub fn firewall() -> Option<Firewall> {
    let active = |unit: &str| read("systemctl", &["is-active", unit]).is_some_and(|t| t.trim() == "active");
    if has("ufw") {
        return Some(Firewall {
            name: "UFW",
            active: active("ufw"),
            commands: vec![("Show rules", "sudo ufw status verbose".into()), ("Turn on", "sudo ufw enable".into()), ("Turn off", "sudo ufw disable".into())],
        });
    }
    has("firewall-cmd").then(|| Firewall {
        name: "firewalld",
        active: active("firewalld"),
        commands: vec![
            ("Show rules", "sudo firewall-cmd --list-all".into()),
            ("Turn on", "sudo systemctl enable --now firewalld".into()),
            ("Turn off", "sudo systemctl disable --now firewalld".into()),
        ],
    })
}

/// Commands for the snapshot tool that's installed.
pub fn snapshots() -> Option<(&'static str, Vec<(&'static str, String)>)> {
    if has("snapper") {
        return Some((
            "Snapper",
            vec![("List", "sudo snapper list".into()), ("Take one now", "sudo snapper create --description 'from the terminal'".into())],
        ));
    }
    has("timeshift").then(|| {
        ("Timeshift", vec![("List", "sudo timeshift --list".into()), ("Take one now", "sudo timeshift --create --comments 'from the terminal'".into())])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_usual_files() {
        assert_eq!(os_name("NAME=x\nPRETTY_NAME=\"Zohara OS\"\n").as_deref(), Some("Zohara OS"));
        assert_eq!(processor("processor\t: 0\nmodel name\t: Intel i5\nprocessor\t: 1\nmodel name\t: Intel i5\n").as_deref(), Some("Intel i5, 2 threads"));
        assert_eq!(memory("MemTotal:       16000000 kB\nMemFree: 1 kB\nMemAvailable:    8000000 kB\n").as_deref(), Some("8.2 GB of 16.4 GB in use"));
        assert_eq!(graphics("01:00.0 VGA compatible controller: NVIDIA RTX 3060 (rev a1)\n02:00.0 Audio device: x"), ["NVIDIA RTX 3060"]);
    }

    #[test]
    fn disks_are_listed_once_and_folders_keep_their_spaces() {
        let t = "Filesystem Type 1B-blocks Used Mounted on\n/dev/sda2 btrfs 1000 250 /\ndevtmpfs devtmpfs 5 0 /dev\n/dev/sda2 btrfs 1000 250 /home\n/dev/sdb1 ext4 200 199 /run/media/me/My Disk\n";
        let d = parse_disks(t);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].percent(), d[1].folder.as_str()), (25, "/run/media/me/My Disk"));
    }

    #[test]
    fn failed_services_come_first() {
        let t = "a.service loaded active running The A\nb.service loaded failed failed Broken B\nc.service not-found inactive dead c\n";
        let s = parse_services(t);
        assert_eq!((s.len(), s[0].name.as_str(), s[0].failed, s[1].description.as_str()), (2, "b", true, "The A"));
    }

    #[test]
    fn a_strange_service_name_never_becomes_a_command() {
        assert_eq!(service_command("sshd", ServiceAction::Restart).as_deref(), Some("sudo systemctl restart sshd"));
        for bad in ["", "a;b", "$(x)", "a b", "-H", "a\nb"] {
            assert_eq!(service_command(bad, ServiceAction::Stop), None, "{bad:?}");
        }
    }

    #[test]
    fn sizes_and_times_read_well() {
        assert_eq!((size(512), size(1_400_000_000), size(999_999)), ("512 B".into(), "1.4 GB".into(), "1.0 MB".into()));
        assert_eq!((duration(5), duration(65), duration(90061)), ("5 s".into(), "1 min 5 s".into(), "1 d 1 h".into()));
    }
}
