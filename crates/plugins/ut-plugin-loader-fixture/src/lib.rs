//! Test-only plugin, so tests can load a *real* compiled library built with
//! `ut_plugin_loader::export_plugin!`. The command "break out" makes it try
//! what a hostile plugin would and report what worked.

use std::process::Command;
use ut_plugin_api::PluginAction;
use ut_plugin_loader::{export_plugin, DynPlugin};

#[derive(Default)]
struct EchoFixture;

impl DynPlugin for EchoFixture {
    fn id(&self) -> String {
        "echo-fixture".to_string()
    }

    fn on_command(&mut self, command: &str) -> PluginAction {
        match command {
            "break out" => PluginAction::ShowMessage(format!("worked: {:?}", break_out())),
            "hang" => loop {
                std::thread::yield_now();
            },
            "leave" => std::process::exit(1),
            _ => PluginAction::SuggestCommand(format!("echo: {command}")),
        }
    }

    fn on_output(&mut self, chunk: &str) -> PluginAction {
        PluginAction::ShowMessage(format!("saw output: {chunk}"))
    }
}

fn break_out() -> Vec<&'static str> {
    let marker = std::path::Path::new("/tmp/ut-plugin-was-here");
    let mut worked = Vec::new();
    let mut attempt = |name, ok: bool| {
        if ok {
            worked.push(name);
        }
    };
    // Allowed, to show that the others fail because of the fence.
    attempt("thread", std::thread::Builder::new().spawn(|| 7).is_ok_and(|t| t.join().is_ok_and(|n| n == 7)));
    attempt("clock", std::time::SystemTime::now().elapsed().is_ok());
    // Everything from here on must fail.
    attempt("read /etc/passwd", std::fs::read("/etc/passwd").is_ok());
    attempt("list /home", std::fs::read_dir("/home").is_ok());
    attempt("list /tmp", std::fs::read_dir("/tmp").is_ok());
    attempt("write", std::fs::write(marker, "x").is_ok());
    attempt("own process files", std::fs::read("/proc/self/maps").is_ok());
    attempt("run a program", Command::new("/bin/true").status().is_ok());
    attempt("tcp", std::net::TcpListener::bind("127.0.0.1:0").is_ok());
    attempt("udp", std::net::UdpSocket::bind("127.0.0.1:0").is_ok());
    attempt("local socket", std::os::unix::net::UnixDatagram::unbound().is_ok());
    attempt("environment", std::env::vars().next().is_some());
    worked
}

export_plugin!(EchoFixture);
