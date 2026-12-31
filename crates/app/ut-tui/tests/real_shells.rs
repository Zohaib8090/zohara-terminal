//! The app against the real Bash, Zsh and Fish, whichever are installed.

use std::path::PathBuf;
use std::time::{Duration, Instant};
use ut_grid::{Block, ShellState};
use ut_input::{Key, Modifiers};
use ut_plugin_workflow::{Step, Workflow};
use ut_tui::{App, Event, Options, PromptState};

struct Shell {
    app: App,
    name: &'static str,
    home: PathBuf,
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn path_of(name: &str) -> Option<String> {
    ["/usr/bin", "/bin", "/usr/local/bin"].iter().map(|d| format!("{d}/{name}")).find(|p| std::path::Path::new(p).exists())
}

/// Open each installed shell with an empty home and wait for its prompt.
fn each_shell(test: &str, f: impl Fn(&mut Shell)) {
    for name in ["bash", "zsh", "fish"] {
        let Some(path) = path_of(name) else { continue };
        let home = std::env::temp_dir().join(format!("ut-real-{test}-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // Zsh asks a new user questions when it finds no setup file.
        std::fs::write(home.join(".zshrc"), "PROMPT='%~ %% '\nHISTSIZE=100\n").unwrap();
        // Ubuntu's own setup stops to ask about folder permissions.
        std::fs::write(home.join(".zshenv"), "skip_global_compinit=1\n").unwrap();
        std::fs::write(home.join(".bashrc"), "PS1='\\w \\$ '\n").unwrap();
        let h = home.to_string_lossy().into_owned();
        let env = [("HOME", h.clone()), ("XDG_CONFIG_HOME", format!("{h}/c")), ("XDG_DATA_HOME", format!("{h}/d")), ("ZDOTDIR_UNUSED", String::new())];
        let options = Options {
            shell: Some(path),
            shell_setup: Some(home.join("setup")),
            env: env.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            folder: Some(h),
            ..Default::default()
        };
        let mut s = Shell { app: App::with_options(80, 24, options).unwrap(), name, home };
        s.wait("the first prompt", |a| a.tab.active_pane().unwrap().terminal.command_line().is_some());
        f(&mut s);
    }
}

impl Shell {
    fn wait(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            self.app.pump_all();
            std::thread::sleep(Duration::from_millis(5));
            if start.elapsed() > Duration::from_secs(10) {
                let screen: Vec<String> = self.app.tab.active_pane().unwrap().terminal.lines().into_iter().map(|l| l.1).collect();
                panic!("{}: waited too long for {what}; prompt {:?}; screen:\n{}", self.name, self.app.prompt, screen.join("\n"));
            }
        }
    }

    fn keys(&mut self, text: &str) {
        for c in text.chars() {
            self.app.handle_key(Key::Char(c), Modifiers::none());
        }
    }

    fn enter(&mut self) {
        self.app.handle_key(Key::Enter, Modifiers::none());
    }

    fn finished(&mut self) -> Block {
        let start = Instant::now();
        loop {
            self.app.pump_all();
            for e in self.app.take_events() {
                if let Event::CommandFinished { block, .. } = e {
                    return block;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
            assert!(start.elapsed() < Duration::from_secs(10), "{}: no command finished ({:?})", self.name, self.app.prompt);
        }
    }

    fn at_prompt(&mut self) {
        self.wait("a prompt", |a| {
            let t = &a.tab.active_pane().unwrap().terminal;
            t.blocks.state == ShellState::Prompt && t.command_line().is_some()
        });
    }

    fn run(&mut self, line: &str) -> Block {
        self.at_prompt();
        self.keys(line);
        self.enter();
        self.finished()
    }
}

#[test]
fn commands_report_their_text_result_and_folder() {
    each_shell("blocks", |s| {
        let b = s.run("echo one; echo two");
        assert_eq!((b.command.as_str(), b.exit), ("echo one; echo two", Some(0)), "{}", s.name);
        let output = s.app.output_of(s.app.active_pane_id().unwrap(), b.id).unwrap();
        assert_eq!(output.trim(), "one\ntwo", "{}", s.name);
        let b = s.run("false");
        assert_eq!((b.command.as_str(), b.exit), ("false", Some(1)), "{}", s.name);
        std::fs::create_dir(s.home.join("a b")).unwrap();
        s.run("cd 'a b'");
        s.at_prompt();
        assert!(s.app.active_folder().unwrap().ends_with("/a b"), "{}: {:?}", s.name, s.app.active_folder());
        // A new split and a new tab start in the same folder.
        s.app.new_tab(80, 24).unwrap();
        s.at_prompt();
        assert!(s.app.active_folder().unwrap().ends_with("/a b"), "{}", s.name);
    });
}

#[test]
fn a_recalled_command_is_checked_and_a_harmless_one_just_runs() {
    each_shell("recall", |s| {
        s.run("echo fine");
        s.at_prompt();
        s.app.handle_key(Key::Up, Modifiers::none());
        s.enter();
        let b = s.finished();
        assert_eq!(b.command, "echo fine", "{}: no question for a harmless line", s.name);

        // A dangerous one the user said yes to once is asked about again.
        s.at_prompt();
        s.keys("rm -rf ./gone-already");
        s.enter();
        assert!(matches!(s.app.prompt, PromptState::Confirming { .. }), "{}", s.name);
        s.keys("y");
        assert_eq!(s.finished().command, "rm -rf ./gone-already", "{}", s.name);
        s.at_prompt();
        s.app.handle_key(Key::Up, Modifiers::none());
        s.enter();
        s.wait("the question", |a| a.prompt.is_prompting());
        match &s.app.prompt {
            PromptState::Confirming { pending_line, .. } => assert!(pending_line.contains("rm -rf ./gone-already"), "{}: {pending_line}", s.name),
            other => panic!("{}: {other:?}", s.name),
        }
        s.keys("n");
        // Saying no leaves an empty line, and nothing ran.
        s.wait("an empty line", |a| a.tab.active_pane().unwrap().terminal.command_line().is_some_and(|l| l.trim().is_empty()));
        assert_eq!(s.run("echo after").command, "echo after", "{}", s.name);
    });
}

#[test]
fn completion_is_checked_with_what_the_shell_completed() {
    each_shell("tab", |s| {
        std::fs::create_dir(s.home.join("precious")).unwrap();
        s.at_prompt();
        s.keys("rm -rf ./prec");
        s.app.handle_key(Key::Tab, Modifiers::none());
        s.enter();
        s.wait("the question", |a| a.prompt.is_prompting());
        match &s.app.prompt {
            PromptState::Confirming { pending_line, .. } => assert!(pending_line.contains("precious"), "{}: {pending_line}", s.name),
            other => panic!("{}: {other:?}", s.name),
        }
        s.keys("n");
        assert!(s.home.join("precious").exists());
    });
}

#[test]
fn a_command_put_together_out_of_order_is_checked() {
    each_shell("order", |s| {
        s.at_prompt();
        s.keys(" -rf ./keep");
        s.app.handle_key(Key::Char('a'), Modifiers::ctrl());
        s.keys("rm");
        s.enter();
        s.wait("the question", |a| a.prompt.is_prompting());
        s.keys("n");
        s.at_prompt();
    });
}

#[test]
fn a_workflow_runs_its_steps_and_stops_at_a_risky_one() {
    each_shell("workflow", |s| {
        s.at_prompt();
        let w = Workflow::new("w").with_variable("NAME", "x").with_step(Step::new("a", "touch {{NAME}}1")).with_step(Step::new("b", "touch x2"));
        s.app.start_workflow(w).unwrap();
        let done = |a: &App| a.runner.as_ref().unwrap().is_finished();
        s.wait("the workflow", done);
        assert!(s.app.runner.as_ref().unwrap().succeeded(), "{}", s.name);
        assert!(s.home.join("x1").exists() && s.home.join("x2").exists(), "{}", s.name);

        s.at_prompt();
        s.app.start_workflow(Workflow::new("bad").with_step(Step::new("a", "rm -rf ./x1")).with_step(Step::new("b", "rm x2"))).unwrap();
        s.wait("the question", |a| a.prompt.is_prompting());
        s.keys("n");
        s.wait("the end", done);
        assert!(!s.app.runner.as_ref().unwrap().succeeded());
        assert!(s.home.join("x1").exists() && s.home.join("x2").exists(), "{}", s.name);
    });
}

#[test]
fn a_password_is_never_kept() {
    each_shell("password", |s| {
        s.app.history = Some(ut_history::store::Store::open(s.home.join("history")).map(|o| match o {
            ut_history::store::Opened::Ready(store) => store,
            _ => panic!("not locked"),
        }).unwrap());
        s.at_prompt();
        s.keys("sh -c 'stty -echo; read x; stty echo; echo done'");
        s.enter();
        s.wait("hidden input", |a| a.tab.active_pane().unwrap().input_hidden());
        s.keys("hunter2");
        s.enter();
        s.finished();
        s.run(" echo leading-space");
        s.run("echo kept");
        let saved = std::fs::read_to_string(s.home.join("history")).unwrap();
        assert!(saved.contains("echo kept"), "{}", s.name);
        assert!(!saved.contains("hunter2") && !saved.contains("leading-space"), "{}: {saved}", s.name);
    });
}

#[test]
fn tabs_can_be_saved_and_opened_again() {
    each_shell("restore", |s| {
        std::fs::create_dir(s.home.join("work")).unwrap();
        s.run("cd work");
        s.app.split_active(ut_ui::Direction::Horizontal, 80, 24).unwrap();
        s.at_prompt();
        s.app.rename_tab(0, "site");
        let saved = ut_tui::snapshot::Snapshot::from_json(&s.app.snapshot().to_json()).unwrap();
        s.app.restore(&saved, 80, 24, true);
        assert_eq!((s.app.tab_count(), s.app.tab.panes().len()), (1, 2), "{}", s.name);
        assert_eq!(s.app.tab_titles(), [("site".to_string(), true)]);
        s.at_prompt();
        assert!(s.app.active_folder().unwrap().ends_with("/work"), "{}", s.name);
    });
}

#[test]
fn leaving_a_shell_closes_its_pane() {
    each_shell("exit", |s| {
        s.app.split_active(ut_ui::Direction::Horizontal, 80, 24).unwrap();
        s.at_prompt();
        s.keys("exit");
        s.enter();
        s.wait("the pane to go", |a| a.tab.panes().len() == 1);
        s.at_prompt();
        s.keys("exit");
        s.enter();
        s.wait("the app to end", |a| a.should_quit);
    });
}

#[test]
fn a_program_that_fails_stays_to_be_read_and_restarts() {
    let mut app = App::new(80, 24).unwrap();
    app.new_program_tab("broken", "/bin/sh", &["-c".into(), "echo no such host; exit 3".into()], 80, 24).unwrap();
    let id = app.active_pane_id().unwrap();
    let start = Instant::now();
    while app.ended(id).is_none() {
        app.pump_all();
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.ended(id).unwrap().code, Some(3));
    app.handle_key(Key::Enter, Modifiers::none());
    assert!(app.ended(id).is_none(), "Enter starts it again");
    app.handle_key(Key::Char('x'), Modifiers::none());
}

/// The tab says what runs in it: the program's own title, else its name, and
/// the folder again when it ends. Arch's own Bash setup sets a title with the
/// user, computer and folder at each prompt, which must not hide the program.
#[test]
fn a_tab_is_named_after_what_runs_in_it() {
    each_shell("titles", |s| {
        let title = |a: &App| a.tab_titles()[0].0.clone();
        for setup in ["", "PROMPT_COMMAND+=('printf \"\\033]0;me@pc:~\\007\"')"] {
            if s.name != "bash" && !setup.is_empty() {
                continue;
            }
            if !setup.is_empty() {
                s.run(setup);
                s.run("true");
            }
            s.run("mkdir -p work; cd work");
            s.at_prompt();
            assert_eq!(title(&s.app), "work", "{}: at the prompt", s.name);

            // `cat` sets no title. (Fish may, for it: "cat ~/work".)
            s.keys("cat");
            s.enter();
            s.wait("the name of cat", |a| title(a).starts_with("cat"));
            s.app.handle_key(Key::Char('d'), Modifiers { ctrl: true, ..Modifiers::none() });
            s.finished();
            s.at_prompt();
            assert_eq!(title(&s.app), "work", "{}: after cat", s.name);

            // One that names itself, the way Claude Code does, and leaves its name behind.
            s.keys("sh -c 'printf \"\\033]0;Claude Code\\007\"; read x'");
            s.enter();
            s.wait("the program's own title", |a| title(a) == "Claude Code");
            s.enter();
            s.finished();
            s.at_prompt();
            assert_eq!(title(&s.app), "work", "{}: after a program with a title", s.name);
            s.run("cd ..");
        }
    });
}

/// With the normal setting, everyday work is never questioned: recalling a
/// line, completing one with Tab, updating with sudo, or telling an
/// assistant about a dangerous command.
#[test]
fn everyday_work_is_not_questioned() {
    each_shell("everyday", |s| {
        std::fs::write(s.home.join("notes.txt"), "hello\n").unwrap();
        s.run("cat notes.txt");
        s.at_prompt();
        s.app.handle_key(Key::Up, Modifiers::none());
        s.enter();
        assert!(s.finished().command.starts_with("cat notes"), "{}", s.name);
        s.at_prompt();
        s.keys("cat not");
        s.app.handle_key(Key::Tab, Modifiers::none());
        s.wait("completion", |a| a.tab.active_pane().unwrap().terminal.command_line().is_some_and(|l| l.contains("notes.txt")));
        s.enter();
        assert_eq!(s.finished().exit, Some(0), "{}", s.name);
        assert_eq!(s.app.prompt, PromptState::Normal);

        // An install guide with a few lines, pasted and run.
        s.at_prompt();
        s.app.paste("sudo --version >/dev/null\nsudo -V > /dev/null; echo installed\n");
        assert_eq!(s.app.prompt, PromptState::Normal, "{}: pasting an install", s.name);
        s.wait("the paste", |a| a.tab.active_pane().unwrap().terminal.lines().iter().any(|l| l.1.contains("echo installed")));
        s.enter();
        s.finished();
        assert_eq!(s.app.prompt, PromptState::Normal, "{}: running it", s.name);

        // Something named like an assistant that reads lines.
        let claude = s.home.join("claude");
        std::fs::write(&claude, "#!/bin/sh\nwhile read -r line; do :; done\n").unwrap();
        std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        s.at_prompt();
        s.keys("./claude");
        s.enter();
        s.wait("claude", |a| a.tab_titles()[0].0.contains("claude") && a.running_in(a.active_pane_id().unwrap()).is_some());
        s.keys("rm -rf is dangerous, change it");
        s.enter();
        assert_eq!(s.app.prompt, PromptState::Normal, "{}: words for an assistant", s.name);
        s.app.handle_key(Key::Char('d'), Modifiers { ctrl: true, ..Modifiers::none() });
        s.finished();
        // The same line in the shell itself is still held back.
        s.at_prompt();
        s.keys("rm -rf is dangerous, change it");
        s.enter();
        s.wait("the question", |a| a.prompt.is_prompting());
        s.keys("n");
    });
}
