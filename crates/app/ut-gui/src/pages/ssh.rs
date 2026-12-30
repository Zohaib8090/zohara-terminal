use super::Do;
use crate::lang::{f, t};
use crate::widgets::*;
use egui::Ui;
use std::path::PathBuf;
use ut_plugin_ssh::{host_block, is_safe_word, parse_ssh_config, HostProfile};

#[derive(Clone, Copy, PartialEq, Default)]
enum Way {
    /// Reach something there from here.
    #[default]
    Here,
    /// Let that computer reach something here.
    There,
    /// Send a browser's traffic through it.
    Proxy,
}

#[derive(Default)]
pub struct Ssh {
    hosts: Option<Vec<HostProfile>>,
    query: String,
    adding: Option<(HostProfile, String)>,
    /// The host a port is being forwarded with, and the form.
    forward: Option<(String, Way, String, String)>,
}

pub fn config_file() -> PathBuf {
    crate::desktop::home().join(".ssh/config")
}

/// Open a connection. The system's own `ssh` does it, so keys, jump hosts,
/// the check of the other computer's identity and the user's settings all
/// work as they do everywhere else.
pub fn connect(alias: &str) -> Do {
    Do::Program { name: alias.to_string(), program: "ssh".into(), args: vec!["--".into(), alias.to_string()] }
}

fn forward_args(way: Way, host: &str, port: &str, target: &str) -> Option<Vec<String>> {
    let number = |p: &str| p.parse::<u16>().ok().filter(|p| *p > 0);
    let port = number(port.trim())?;
    let mut args = vec!["-N".to_string(), "-o".into(), "ExitOnForwardFailure=yes".into()];
    let target = target.trim();
    // "8080" means that port on the computer itself.
    let target = if number(target).is_some() { format!("localhost:{target}") } else { target.to_string() };
    let good = target.rsplit_once(':').is_some_and(|(h, p)| is_safe_word(h) && number(p).is_some());
    match way {
        Way::Here if good => args.extend(["-L".into(), format!("127.0.0.1:{port}:{target}")]),
        Way::There if good => args.extend(["-R".into(), format!("{port}:{target}")]),
        Way::Proxy => args.extend(["-D".into(), format!("127.0.0.1:{port}")]),
        _ => return None,
    }
    args.extend(["--".into(), host.to_string()]);
    Some(args)
}

impl Ssh {
    pub fn hosts(&mut self) -> &[HostProfile] {
        self.hosts.get_or_insert_with(|| {
            let mut hosts = parse_ssh_config(&std::fs::read_to_string(config_file()).unwrap_or_default());
            hosts.retain(|h| is_safe_word(&h.alias));
            hosts
        })
    }

    pub fn show(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        if self.adding.is_some() {
            self.form(ui, out);
            return;
        }
        if self.forward.is_some() {
            self.forward_form(ui, out);
            return;
        }
        note(ui, "Computers from your SSH settings. Connecting uses the system's ssh with your own keys.");
        search_box(ui, "ssh-search", &mut self.query, "Search, or type user@address");
        let query = self.query.trim().to_string();
        let hosts: Vec<_> = self.hosts().iter().filter(|h| query.is_empty() || format!("{} {}", h.alias, h.hostname.as_deref().unwrap_or("")).to_lowercase().contains(&query.to_lowercase())).cloned().collect();
        if hosts.is_empty() && is_safe_word(&query) {
            if main_button(ui, "Connect").clicked() {
                out.push(connect(&query));
            }
        } else if hosts.is_empty() {
            note(ui, "No computers saved yet.");
        }
        for h in &hosts {
            separator(ui);
            ui.push_id(&h.alias, |ui| {
                ui.label(egui::RichText::new(&h.alias).size(14.5));
                let mut words = format!("{}{}", h.user.as_deref().map(|u| format!("{u}@")).unwrap_or_default(), h.hostname.as_deref().unwrap_or(&h.alias));
                if let Some(p) = h.port {
                    words.push_str(&format!(":{p}"));
                }
                if let Some(j) = &h.proxy_jump {
                    words.push_str(&format!("  ({} {j})", t("through")));
                }
                detail(ui, &words);
                across(ui, |ui| {
                    if action(ui, "Connect").clicked() {
                        out.push(connect(&h.alias));
                    }
                    if action(ui, "Move files").clicked() {
                        out.push(Do::Program { name: format!("{} files", h.alias), program: "sftp".into(), args: vec!["--".into(), h.alias.clone()] });
                    }
                    if action(ui, "Forward a port").clicked() {
                        self.forward = Some((h.alias.clone(), Way::Here, "8080".into(), "8080".into()));
                    }
                    if action(ui, "Send my key").on_hover_text(t("Lets you connect without a password")).clicked() {
                        out.push(Do::Run(format!("ssh-copy-id -- {}", h.alias)));
                    }
                });
            });
        }
        ui.add_space(8.0);
        if button(ui, "Add a computer").clicked() {
            self.adding = Some(Default::default());
        }
    }

    fn form(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        let Some((h, port)) = &mut self.adding else { return };
        section(ui, "Add a computer");
        field(ui, "Short name", &mut h.alias, "server");
        let optional = |ui: &mut Ui, name: &str, slot: &mut Option<String>, hint: &str| {
            let mut text = slot.take().unwrap_or_default();
            field(ui, name, &mut text, hint);
            *slot = Some(text).filter(|t| !t.is_empty());
        };
        optional(ui, "Address", &mut h.hostname, "203.0.113.7");
        optional(ui, "User name there", &mut h.user, "");
        field(ui, "Port", port, "22");
        optional(ui, "Key file", &mut h.identity_file, "~/.ssh/id_ed25519");
        optional(ui, "Connect through", &mut h.proxy_jump, "");
        h.port = port.trim().parse().ok();
        let block = host_block(h).filter(|_| h.hostname.is_some() && (port.trim().is_empty() || h.port.is_some()));
        let mut done = false;
        across(ui, |ui| {
            if ui.add_enabled_ui(block.is_some(), |ui| main_button(ui, "Add")).inner.clicked() {
                let saved = block.map(|b| append_private(&config_file(), &b)).unwrap_or(Ok(()));
                match saved {
                    Ok(()) => done = true,
                    Err(e) => out.push(Do::Notice(f("It could not be saved: {}", &[&e.to_string()]))),
                }
            }
            done |= button(ui, "Cancel").clicked();
        });
        if done {
            self.adding = None;
            self.hosts = None;
        }
    }

    fn forward_form(&mut self, ui: &mut Ui, out: &mut Vec<Do>) {
        let Some((host, way, port, target)) = &mut self.forward else { return };
        section(ui, "Forward a port");
        choice(ui, way, &[(Way::Here, "Theirs to here"), (Way::There, "Mine to there"), (Way::Proxy, "As a proxy")]);
        match way {
            Way::Here => {
                field(ui, "Port on this computer", port, "8080");
                field(ui, "Port or address:port over there", target, "8080");
            }
            Way::There => {
                field(ui, "Port over there", port, "8080");
                field(ui, "Port or address:port here", target, "8080");
            }
            Way::Proxy => {
                field(ui, "Port on this computer", port, "1080");
                note(ui, "Set your browser's SOCKS proxy to 127.0.0.1 and this port.");
            }
        }
        note(ui, "It works while its tab is open.");
        let args = forward_args(*way, host, port, target);
        let mut done = false;
        across(ui, |ui| {
            if ui.add_enabled_ui(args.is_some(), |ui| main_button(ui, "Start")).inner.clicked() {
                if let Some(args) = args {
                    out.push(Do::Program { name: format!("{host}: {}", port.trim()), program: "ssh".into(), args });
                }
                done = true;
            }
            done |= button(ui, "Cancel").clicked();
        });
        if done {
            self.forward = None;
        }
    }
}

/// Add to the end of a file only the user can read, making it if needed.
fn append_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(dir) = path.parent().filter(|d| !d.exists()) {
        std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    }
    std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarding_only_listens_on_this_computer_and_refuses_odd_input() {
        let a = forward_args(Way::Here, "web", "8080", "80").unwrap();
        assert!(a.contains(&"127.0.0.1:8080:localhost:80".to_string()));
        assert_eq!(a.last().unwrap(), "web");
        for (port, target) in [("0", "80"), ("99999", "80"), ("80", "x y:80"), ("80", "host"), ("80", "-oX:80")] {
            assert_eq!(forward_args(Way::Here, "web", port, target), None, "{port} {target}");
        }
        assert!(forward_args(Way::Proxy, "web", "1080", "").is_some());
    }
}
