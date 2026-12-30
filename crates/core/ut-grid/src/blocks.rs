//! Command blocks: which rows belong to which command, and how it ended.
//!
//! The shell tells us with the marks many terminals share (OSC 133, first
//! used by FinalTerm): `A` before the prompt, `B` after it, `C` when a
//! command starts running, `D;<status>` when it ends. The command's own
//! text comes with `OSC 633;E`, VS Code's addition. `ut-shell` holds the
//! snippets that make Bash, Zsh and Fish send them.
//!
//! These marks are information for showing and searching. **Nothing that
//! decides whether a command is safe may trust them to skip a check**: any
//! program can print them.

use std::time::{SystemTime, UNIX_EPOCH};

/// How many finished commands are remembered per terminal.
const LIMIT: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Block {
    /// Starts at 1; rows refer to it (`RowInfo::prompt`, `RowInfo::output`).
    pub id: u32,
    pub command: String,
    pub directory: Option<String>,
    /// Unix time in milliseconds.
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
    pub exit: Option<i32>,
}

impl Block {
    pub fn is_running(&self) -> bool {
        self.started_ms.is_some() && self.finished_ms.is_none()
    }

    pub fn duration_ms(&self) -> Option<u64> {
        Some(self.finished_ms?.saturating_sub(self.started_ms?))
    }

    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|e| e != 0)
    }
}

/// Where the shell is in its loop, as far as its marks tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellState {
    /// The shell sends no marks.
    #[default]
    Unknown,
    /// Drawing the prompt or waiting for a command.
    Prompt,
    Running,
}

#[derive(Debug, Clone, Default)]
pub struct Blocks {
    list: Vec<Block>,
    next_id: u32,
    pub state: ShellState,
    pending_command: Option<String>,
    /// Commands that ended since [`Blocks::take_finished`] was last called.
    finished: Vec<Block>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Blocks {
    pub fn all(&self) -> &[Block] {
        &self.list
    }

    pub fn get(&self, id: u32) -> Option<&Block> {
        self.list.iter().rev().find(|b| b.id == id)
    }

    pub fn last(&self) -> Option<&Block> {
        self.list.last()
    }

    /// The command that is running now.
    pub fn running(&self) -> Option<&Block> {
        self.list.last().filter(|b| self.state == ShellState::Running && b.is_running())
    }

    pub fn take_finished(&mut self) -> Vec<Block> {
        std::mem::take(&mut self.finished)
    }

    /// A prompt starts. Returns the block it belongs to.
    pub(crate) fn prompt(&mut self) -> u32 {
        self.state = ShellState::Prompt;
        self.pending_command = None;
        // A prompt drawn again (a resize, an empty Enter) reuses its block.
        if let Some(last) = self.list.last() {
            if last.started_ms.is_none() {
                return last.id;
            }
        }
        self.next_id += 1;
        self.list.push(Block { id: self.next_id, ..Default::default() });
        if self.list.len() > LIMIT {
            self.list.drain(..LIMIT / 10);
        }
        self.next_id
    }

    pub(crate) fn command_text(&mut self, text: String) {
        self.pending_command = Some(text);
    }

    /// The command starts running. Returns its block if there was a prompt.
    pub(crate) fn start(&mut self, on_screen: Option<String>, directory: Option<String>) -> Option<u32> {
        let command = self.pending_command.take().or(on_screen).unwrap_or_default();
        self.state = ShellState::Running;
        let block = self.list.last_mut().filter(|b| b.started_ms.is_none())?;
        block.command = command.trim_end().to_string();
        block.directory = directory;
        block.started_ms = Some(now_ms());
        Some(block.id)
    }

    pub(crate) fn finish(&mut self, exit: Option<i32>) {
        if self.state != ShellState::Running {
            return;
        }
        self.state = ShellState::Prompt;
        if let Some(block) = self.list.last_mut().filter(|b| b.is_running()) {
            block.finished_ms = Some(now_ms());
            block.exit = exit;
            if !block.command.is_empty() {
                self.finished.push(block.clone());
            }
        }
    }
}

/// Undo the escaping of `OSC 633;E`: `\\` and `\xHH`.
pub(crate) fn unescape(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let raw = text.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && i + 1 < raw.len() {
            if raw[i + 1] == b'x' {
                let hex = raw.get(i + 2..i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                if let Some(b) = hex {
                    bytes.push(b);
                    i += 4;
                    continue;
                }
            } else if raw[i + 1] == b'\\' {
                bytes.push(b'\\');
                i += 2;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_what_the_shell_sends() {
        assert_eq!(unescape(r"echo a\x3b echo b"), "echo a; echo b");
        assert_eq!(unescape(r"printf '\\n'"), r"printf '\n'");
        assert_eq!(unescape("ls\\x0apwd"), "ls\npwd");
        assert_eq!(unescape(r"odd\"), r"odd\");
    }

    #[test]
    fn a_command_goes_from_prompt_to_finished() {
        let mut b = Blocks::default();
        assert_eq!(b.state, ShellState::Unknown);
        let id = b.prompt();
        assert_eq!(b.prompt(), id, "a redrawn prompt is the same block");
        b.command_text("make".into());
        assert_eq!(b.start(None, Some("/src".into())), Some(id));
        assert_eq!(b.running().unwrap().command, "make");
        b.finish(Some(2));
        assert!(b.running().is_none());
        let done = b.take_finished();
        assert_eq!(done.len(), 1);
        assert!(done[0].failed() && done[0].duration_ms().is_some());
        assert_ne!(b.prompt(), id);
    }

    #[test]
    fn an_empty_enter_is_not_a_command() {
        let mut b = Blocks::default();
        b.prompt();
        b.finish(Some(0));
        b.prompt();
        assert!(b.take_finished().is_empty());
        assert_eq!(b.all().len(), 1);
    }
}
