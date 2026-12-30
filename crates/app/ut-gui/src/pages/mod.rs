//! The pages that open at the window's side. A page never acts on the
//! terminal itself: it returns [`Do`]s, and the window carries them out,
//! so every command from a page goes through the same check as typing.

pub mod assistant;
pub mod history;
pub mod keys;
pub mod learn;
pub mod packages;
pub mod sessions;
pub mod settings;
pub mod ssh;
pub mod system;
pub mod workflows;

use std::sync::mpsc;
use ut_plugin_workflow::Workflow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    History,
    Workflows,
    Ssh,
    Sessions,
    Packages,
    System,
    Learn,
    Assistant,
    Keys,
    Settings,
}

impl Page {
    pub const ALL: [Page; 10] =
        [Page::History, Page::Workflows, Page::Ssh, Page::Sessions, Page::Packages, Page::System, Page::Learn, Page::Assistant, Page::Keys, Page::Settings];

    /// The page's name as an action, for the menu and the palette.
    pub fn id(self) -> &'static str {
        match self {
            Page::History => "page-history",
            Page::Workflows => "page-workflows",
            Page::Ssh => "page-ssh",
            Page::Sessions => "page-sessions",
            Page::Packages => "page-packages",
            Page::System => "page-system",
            Page::Learn => "page-learn",
            Page::Assistant => "page-assistant",
            Page::Keys => "page-keys",
            Page::Settings => "page-settings",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Page::History => "Command history",
            Page::Workflows => "Workflows",
            Page::Ssh => "Other computers",
            Page::Sessions => "Kept sessions",
            Page::Packages => "Packages",
            Page::System => "This computer",
            Page::Learn => "Learn the terminal",
            Page::Assistant => "Assistant",
            Page::Keys => "Keyboard shortcuts",
            Page::Settings => "Settings",
        }
    }
}

/// Something a page asks the window to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Put a command on the shell's line for the user to look at.
    Type(String),
    /// The same, then press Enter through the usual check.
    Run(String),
    /// Open a tab running one program.
    Program { name: String, program: String, args: Vec<String> },
    Copy(String),
    Open(String),
    Workflow(Workflow),
    Notice(String),
    /// Look closer at a settings change: `true` also saves it.
    Settings(bool),
    /// Ask yes or no first.
    Ask { question: String, yes: &'static str, then: Box<Do> },
    Page(Page),
    // Things pages can't do to their own data while it's borrowed.
    DeleteWorkflow(String),
    CloseSession(String),
    ClearHistory,
    ForgetCommand(String),
    StarCommand(String, bool),
    ImportHistory,
    LockHistory(String),
    UnlockHistory(String),
    RemoveHistoryLock,
    ResetSettings,
    SaveReport,
}

/// Work done off the drawing thread, such as asking pacman.
pub struct Job<T> {
    from: Option<mpsc::Receiver<T>>,
    pub done: Option<T>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Job { from: None, done: None }
    }
}

impl<T: Send + 'static> Job<T> {
    pub fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        self.from = Some(rx);
    }

    pub fn busy(&self) -> bool {
        self.from.is_some()
    }

    /// Take in the result if it has arrived.
    pub fn poll(&mut self) {
        match self.from.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(v)) => {
                self.done = Some(v);
                self.from = None;
            }
            // The work panicked: stop waiting for it.
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.from = None,
            _ => {}
        }
    }
}

/// "3 min ago", for a Unix time in seconds.
pub fn ago(then: u64) -> String {
    let now = ut_grid::blocks::now_ms() / 1000;
    match now.saturating_sub(then) {
        0..=59 => crate::lang::t("just now"),
        s @ 60..=3599 => crate::lang::f("{} min ago", &[&(s / 60).to_string()]),
        s @ 3600..=86399 => crate::lang::f("{} h ago", &[&(s / 3600).to_string()]),
        s => crate::lang::f("{} days ago", &[&(s / 86400).to_string()]),
    }
}
