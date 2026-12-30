//! `zohara session`: shells that keep running after their window closes.

use std::path::Path;
use std::process::ExitCode;
use ut_daemon::client::{self, End};
use ut_daemon::Request;

const HELP: &str = "zohara session: shells that keep running after their window closes

    zohara session new [NAME]        start one and connect to it
    zohara session attach NAME       connect to one that is running
    zohara session list [--json]     show them
    zohara session rename OLD NEW
    zohara session close NAME        end one

Ctrl+] leaves a session running and returns to your shell.";

pub fn main(args: &[String]) -> ExitCode {
    let path = client::socket_path();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["serve"] => client::run(&path, true),
        ["list"] => {
            for s in client::list(&path) {
                println!("{}\t{}x{}", s.name, s.cols, s.rows);
            }
            Ok(())
        }
        ["list", "--json"] => {
            println!("{}", serde_json::to_string(&client::list(&path)).unwrap_or_default());
            Ok(())
        }
        ["new"] => new(&path, &free_name(&path)),
        ["new", name] => new(&path, name),
        ["attach", name] => attach(&path, name),
        ["rename", from, to] => client::request(&path, &Request::Rename { from: from.to_string(), to: to.to_string() }).map(|_| ()),
        ["close", name] => client::request(&path, &Request::Close { name: name.to_string() }).map(|_| ()),
        [] | ["--help" | "-h" | "help"] => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("zohara session: {e}");
            ExitCode::FAILURE
        }
    }
}

fn free_name(path: &Path) -> String {
    let taken: Vec<String> = client::list(path).into_iter().map(|s| s.name).collect();
    (1..).map(|n| n.to_string()).find(|n| !taken.contains(n)).unwrap_or_default()
}

fn new(path: &Path, name: &str) -> std::io::Result<()> {
    client::ensure_running(path, &std::env::current_exe()?, &["session", "serve"])?;
    client::request(path, &Request::Create { name: name.to_string(), cols: 80, rows: 24, start: Some(client::shell_start()) })?;
    attach(path, name)
}

fn attach(path: &Path, name: &str) -> std::io::Result<()> {
    match client::attach(path, name)? {
        End::Detached => println!("Left \"{name}\" running. Come back with: zohara session attach {name}"),
        End::Finished => println!("\"{name}\" has ended."),
    }
    Ok(())
}
