//! [`Terminal`]: cursor + modes + two [`Grid`]s (primary/alternate),
//! updated by applying [`AnsiEvent`]s from `ut-ansi`.

use crate::blocks::{unescape, Blocks, ShellState};
use crate::grid::{Cell, Color, Grid, RowInfo, Style};
use ut_ansi::{AnsiEvent, AnsiParser, CsiEvent};
use unicode_width::UnicodeWidthChar;

/// Characters that count as part of a word for double-click selection:
/// letters and digits plus the punctuation that shows up inside paths,
/// URLs and flags, so a double click grabs `/usr/lib/foo.so` or
/// `https://example.com/a?b=c` in one go.
fn is_word_char(text: &str) -> bool {
    text.chars().next().is_some_and(|c| c.is_alphanumeric() || "_-./~:@%+=?&#".contains(c))
}

/// Walk from `col` to the start (or end) of the word under it.
fn word_edge(cells: &[Cell], col: usize, forward: bool) -> usize {
    if cells.is_empty() {
        return col;
    }
    let col = col.min(cells.len() - 1);
    let in_word = |i: usize| cells[i].width == 0 || is_word_char(&cells[i].text);
    if !in_word(col) {
        return col;
    }
    let mut i = col;
    if forward {
        while i + 1 < cells.len() && in_word(i + 1) {
            i += 1;
        }
    } else {
        while i > 0 && in_word(i - 1) {
            i -= 1;
        }
    }
    i
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SavedCursor {
    col: usize,
    row: usize,
    style: Style,
}

/// A headless terminal: applies ANSI events and maintains grid + cursor + modes.
pub struct Terminal {
    parser: AnsiParser,
    primary: Grid,
    alternate: Grid,
    using_alternate: bool,
    pub cursor_col: usize,
    pub cursor_row: usize,
    pub cursor_visible: bool,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    style: Style,
    saved_cursor: Option<SavedCursor>,
    scroll_top: usize,
    scroll_bottom: usize,
    /// DECAWM: auto-wrap at right margin.
    autowrap: bool,
    /// Pending-wrap flag: the cursor logically sits past the last column
    /// and the next printed character should wrap first.
    wrap_pending: bool,
    pub insert_mode: bool,
    pub origin_mode: bool,
    pub bracketed_paste: bool,
    pub mouse_reporting: MouseMode,
    pub application_cursor_keys: bool,
    pub application_keypad: bool,
    pub title: String,
    pub icon_name: String,
    /// OSC 7: `file://host/path` reported by the shell for the cwd.
    pub reported_cwd: Option<String>,
    /// Addresses from OSC 8, oldest first, and the number of the first one.
    links: std::collections::VecDeque<String>,
    first_link: u32,
    /// What printed text links to now; 0 is nothing.
    link: u32,
    pub bell_count: u64,
    pub synchronized_output: bool,
    /// DECSET 1006: report mouse events in SGR form (`CSI < b;x;y M/m`)
    /// instead of the old single-byte form, which can't describe columns
    /// past 223 — any wide window needs this.
    pub mouse_sgr: bool,
    /// How many lines the view is scrolled back into history (0 = live
    /// bottom). Kept pinned to the same text while output arrives — see
    /// [`Terminal::feed`].
    view_offset: usize,
    selection: Option<Selection>,
    /// Clipboard writes programs asked for with OSC 52, oldest first.
    /// Nothing is applied here — the app decides (it's off unless the user
    /// turns it on). Clipboard *reads* (`OSC 52 ; c ; ?`) are never queued
    /// or answered: letting any program, possibly on a remote machine over
    /// SSH, read the clipboard would leak whatever the user last copied.
    clipboard_requests: Vec<String>,
    /// Commands and their output, when the shell sends marks for them.
    pub blocks: Blocks,
    /// Where typing starts after the prompt: `(absolute line, column)`.
    /// Gone after a resize until the shell draws its prompt again.
    input_start: Option<(u64, usize)>,
    /// Answers to questions programs asked (cursor position, terminal
    /// kind, colours). The session layer writes them to the program.
    replies: Vec<u8>,
    /// Text and background colour, for programs that ask (OSC 10 and 11) to
    /// pick a light or dark look.
    pub default_colors: ((u8, u8, u8), (u8, u8, u8)),
    default_cursor: (CursorShape, bool),
    pub(crate) pictures: crate::pictures::Pictures,
}

/// What a selection snaps to while it's dragged out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionKind {
    /// Character by character (single click + drag).
    #[default]
    Simple,
    /// Whole words (double click).
    Word,
    /// Whole lines (triple click).
    Line,
}

/// A selected range of text. Points are `(absolute line, column)` — see
/// `Grid::first_line_number` — so the selection stays on the same text
/// when output scrolls the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (u64, usize),
    pub head: (u64, usize),
    pub kind: SelectionKind,
}

impl Selection {
    /// `(start, end)` in reading order, both inclusive, widened to word or
    /// line edges for those kinds (needs the grid to find word edges).
    fn ordered(&self) -> ((u64, usize), (u64, usize)) {
        if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseMode {
    #[default]
    Off,
    X10,
    Normal,
    ButtonEvent,
    AnyEvent,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Self {
        Terminal {
            parser: AnsiParser::new(),
            primary: Grid::new(cols, rows),
            alternate: Grid::new(cols, rows),
            using_alternate: false,
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            cursor_shape: CursorShape::default(),
            cursor_blink: true,
            style: Style::default(),
            saved_cursor: None,
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1),
            autowrap: true,
            wrap_pending: false,
            insert_mode: false,
            origin_mode: false,
            bracketed_paste: false,
            mouse_reporting: MouseMode::Off,
            application_cursor_keys: false,
            application_keypad: false,
            title: String::new(),
            icon_name: String::new(),
            reported_cwd: None,
            links: Default::default(),
            first_link: 1,
            link: 0,
            bell_count: 0,
            synchronized_output: false,
            mouse_sgr: false,
            view_offset: 0,
            selection: None,
            clipboard_requests: Vec::new(),
            blocks: Blocks::default(),
            input_start: None,
            replies: Vec::new(),
            default_cursor: (CursorShape::default(), true),
            pictures: Default::default(),
            default_colors: ((228, 228, 231), (20, 20, 23)),
        }
    }

    /// How many lines of history to keep.
    /// The cursor the user prefers, used until a program picks one and
    /// whenever a program asks for "the default".
    pub fn set_default_cursor(&mut self, shape: CursorShape, blink: bool) {
        if (self.cursor_shape, self.cursor_blink) == self.default_cursor {
            (self.cursor_shape, self.cursor_blink) = (shape, blink);
        }
        self.default_cursor = (shape, blink);
    }

    pub fn set_scrollback_limit(&mut self, lines: usize) {
        self.primary.scrollback_limit = lines;
    }

    /// Take the answers programs are waiting for since last time.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// Queue an answer. A program that floods questions and never reads
    /// can't grow this without end.
    pub(crate) fn reply(&mut self, text: &str) {
        if self.replies.len() < 4096 {
            self.replies.extend_from_slice(text.as_bytes());
        }
    }

    /// Parse `bytes` (e.g. freshly read from a PTY) and apply the resulting events.
    pub fn feed(&mut self, bytes: &[u8]) {
        let pushed_before = self.primary.lines_pushed();
        let events = self.parser.feed(bytes);
        for event in &events {
            self.apply(event);
        }
        // Scrolled back? Then lines that scrolled into history underneath
        // the view move it further from the bottom, so the text the user is
        // reading stays put instead of sliding away.
        if self.view_offset > 0 {
            let pushed = (self.primary.lines_pushed() - pushed_before) as usize;
            self.view_offset = (self.view_offset + pushed).min(self.primary.total_scrollback_lines());
        }
    }

    /// Apply a single already-parsed event. Exposed so events can come from
    /// somewhere other than this terminal's own parser (a recording, a
    /// test, another `ut-ansi` instance shared across panes, etc.).
    pub fn apply(&mut self, event: &AnsiEvent) {
        match event {
            AnsiEvent::Print(c) => self.put_char(*c),
            AnsiEvent::Execute(byte) => self.execute(*byte),
            AnsiEvent::Csi(csi) => self.csi_dispatch(csi),
            AnsiEvent::Esc { intermediates, byte, .. } => self.esc_dispatch(intermediates, *byte),
            AnsiEvent::Osc(osc) => self.osc_dispatch(osc),
            // Of the device control strings only Sixel is understood.
            AnsiEvent::DcsHook(h) if h.action == 'q' && h.intermediates.is_empty() => {
                self.sixel_begin(h.params.get(1).and_then(|p| p.first().copied()).unwrap_or(0));
            }
            AnsiEvent::DcsHook(_) => {}
            AnsiEvent::DcsPut(byte) => self.sixel_put(*byte),
            AnsiEvent::DcsUnhook => self.sixel_end(),
            AnsiEvent::Application(data) => self.application_command(data),
        }
    }

    pub fn grid(&self) -> &Grid {
        if self.using_alternate { &self.alternate } else { &self.primary }
    }

    pub(crate) fn grid_mut(&mut self) -> &mut Grid {
        if self.using_alternate { &mut self.alternate } else { &mut self.primary }
    }

    pub fn cols(&self) -> usize {
        self.grid().cols
    }

    pub fn rows(&self) -> usize {
        self.grid().rows
    }

    pub fn is_alternate_screen(&self) -> bool {
        self.using_alternate
    }

    // ---- Scrolled-back view -------------------------------------------
    //
    // The *view* is what a front end draws: normally the live screen, but
    // after the user scrolls back it starts `view_offset` lines up in
    // history. View row `r` is absolute line `view_line_number(r)`.

    /// How many lines the view is scrolled back (0 = showing the live screen).
    pub fn view_offset(&self) -> usize {
        self.view_offset
    }

    /// Lines of history the view can scroll back through. The alternate
    /// screen (vim, less, htop) has none — those programs own the screen.
    pub fn scrollback_len(&self) -> usize {
        if self.using_alternate { 0 } else { self.primary.total_scrollback_lines() }
    }

    /// Scroll the view: positive `lines` moves back into history, negative
    /// moves toward the live screen. Clamped to what exists.
    pub fn scroll_view(&mut self, lines: isize) {
        let max = self.scrollback_len() as isize;
        self.view_offset = (self.view_offset as isize + lines).clamp(0, max) as usize;
    }

    /// Jump back to the live screen (e.g. when the user types).
    pub fn scroll_view_to_bottom(&mut self) {
        self.view_offset = 0;
    }

    /// Absolute line number of view row `view_row`.
    pub fn view_line_number(&self, view_row: usize) -> u64 {
        self.grid().lines_pushed() + view_row as u64 - self.view_offset as u64
    }

    /// The cells of view row `view_row` (scrollback or screen). Rows may be
    /// shorter than the current width; callers pad.
    pub fn view_row(&self, view_row: usize) -> &[Cell] {
        self.grid().line(self.view_line_number(view_row)).map(|(cells, _)| cells).unwrap_or(&[])
    }

    /// Where the cursor sits in the view, or `None` while it's scrolled
    /// out of sight.
    pub fn view_cursor(&self) -> Option<(usize, usize)> {
        let row = self.cursor_row + self.view_offset;
        (row < self.rows()).then_some((self.cursor_col, row))
    }

    /// What's known about view row `view_row` (command marks, wrapping).
    pub fn view_row_info(&self, view_row: usize) -> RowInfo {
        self.grid().line_info(self.view_line_number(view_row)).map(|(_, i)| i).unwrap_or_default()
    }

    /// Scroll so absolute line `line` is on screen, about a third down.
    pub fn scroll_to_line(&mut self, line: u64) {
        let top = self.grid().lines_pushed();
        let first_visible = top - self.view_offset as u64;
        if line >= first_visible && line < first_visible + self.rows() as u64 {
            return;
        }
        let wanted = line.saturating_sub(self.rows() as u64 / 3);
        self.view_offset = (top.saturating_sub(wanted) as usize).min(self.scrollback_len());
    }

    // ---- Whole lines, for search, export and command blocks -------------

    /// Every line kept (history, then the screen down to its last text),
    /// with its absolute number. Rows are given as they are, not joined.
    pub fn lines(&self) -> Vec<(u64, String)> {
        let grid = self.grid();
        let first = if self.using_alternate { grid.lines_pushed() } else { grid.first_line_number() };
        let end = grid.lines_pushed() + grid.rows as u64;
        let mut out: Vec<(u64, String)> = (first..end).map(|n| (n, self.line_text(n))).collect();
        while out.last().is_some_and(|(_, t)| t.is_empty()) {
            out.pop();
        }
        out
    }

    /// One line's text without trailing spaces.
    pub fn line_text(&self, line: u64) -> String {
        let mut text: String = match self.grid().line(line) {
            Some((cells, _)) => cells.iter().filter(|c| c.width != 0).map(|c| c.text.as_str()).collect(),
            None => String::new(),
        };
        text.truncate(text.trim_end_matches(' ').len());
        text
    }

    /// Lines `from..to` joined into text; soft-wrapped rows become one line.
    pub fn text_between(&self, from: u64, to: u64) -> String {
        let mut out = String::new();
        for n in from..to {
            let Some((cells, wrapped)) = self.grid().line(n) else { continue };
            let text: String = cells.iter().filter(|c| c.width != 0).map(|c| c.text.as_str()).collect();
            if wrapped {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end_matches(' '));
                out.push('\n');
            }
        }
        out.truncate(out.trim_end_matches('\n').len());
        out
    }

    /// The line command block `id`'s prompt starts on, if it's still kept.
    pub fn block_line(&self, id: u32) -> Option<u64> {
        let grid = &self.primary;
        let end = grid.lines_pushed() + grid.rows as u64;
        (grid.first_line_number()..end).rev().find(|&n| grid.line_info(n).is_some_and(|(_, i)| i.prompt == id))
    }

    /// Command block `id`'s output lines, `from..to`.
    pub fn block_output(&self, id: u32) -> Option<(u64, u64)> {
        let grid = &self.primary;
        let end = grid.lines_pushed() + grid.rows as u64;
        let info = |n: u64| grid.line_info(n).map(|(_, i)| i).unwrap_or_default();
        let from = (grid.first_line_number()..end).rev().find(|&n| info(n).output == id)?;
        let mut to = from;
        while to < end && !(info(to).prompt != 0 && info(to).prompt != id) {
            to += 1;
        }
        Some((from, to))
    }

    /// What the shell shows after its prompt right now: the command line
    /// as edited so far, whoever edited it (typing, history, completion).
    /// `None` when the shell sends no marks or the place was lost.
    pub fn command_line(&self) -> Option<String> {
        if self.blocks.state != ShellState::Prompt || self.using_alternate {
            return None;
        }
        let (line, col) = self.input_start?;
        let grid = self.grid();
        let last = grid.lines_pushed() + grid.rows as u64;
        let cursor = grid.lines_pushed() + self.cursor_row as u64;
        if line > cursor {
            return None;
        }
        let mut out = String::new();
        let mut n = line;
        while n < last {
            let Some((cells, wrapped)) = grid.line(n) else { break };
            let from = if n == line { col.min(cells.len()) } else { 0 };
            out.extend(cells[from..].iter().filter(|c| c.width != 0).map(|c| c.text.as_str()));
            if !wrapped && n >= cursor {
                break;
            }
            if !wrapped {
                out.truncate(out.trim_end_matches(' ').len());
                out.push('\n');
            }
            n += 1;
        }
        Some(out.trim_end().to_string())
    }

    /// The whole logical line the cursor is on, prompt included, for
    /// shells that send no marks.
    pub fn cursor_line_text(&self) -> String {
        let grid = self.grid();
        let mut n = grid.lines_pushed() + self.cursor_row as u64;
        while n > grid.first_line_number() && grid.line(n - 1).is_some_and(|(_, wrapped)| wrapped) {
            n -= 1;
        }
        let mut out = String::new();
        while let Some((cells, wrapped)) = grid.line(n) {
            out.extend(cells.iter().filter(|c| c.width != 0).map(|c| c.text.as_str()));
            if !wrapped {
                break;
            }
            n += 1;
        }
        out.trim_end().to_string()
    }

    // ---- Selection ------------------------------------------------------

    /// Select everything that's kept.
    pub fn select_all(&mut self) {
        let lines = self.lines();
        if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
            self.selection = Some(Selection { anchor: (first.0, 0), head: (last.0, usize::MAX), kind: SelectionKind::Line });
        }
    }

    /// Start a new selection at view cell `(view_row, col)`.
    pub fn start_selection(&mut self, view_row: usize, col: usize, kind: SelectionKind) {
        let point = (self.view_line_number(view_row), col);
        self.selection = Some(Selection { anchor: point, head: point, kind });
    }

    /// Move the selection's free end to view cell `(view_row, col)`.
    pub fn extend_selection(&mut self, view_row: usize, col: usize) {
        let point = (self.view_line_number(view_row), col);
        if let Some(sel) = self.selection.as_mut() {
            sel.head = point;
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    /// The selection's first and last cells, inclusive, in reading order,
    /// snapped out to word or line edges for those kinds.
    fn selection_bounds(&self) -> Option<((u64, usize), (u64, usize))> {
        let sel = self.selection?;
        let (mut start, mut end) = sel.ordered();
        match sel.kind {
            SelectionKind::Simple => {}
            SelectionKind::Line => {
                start.1 = 0;
                end.1 = usize::MAX;
            }
            SelectionKind::Word => {
                if let Some((cells, _)) = self.grid().line(start.0) {
                    start.1 = word_edge(cells, start.1, false);
                }
                if let Some((cells, _)) = self.grid().line(end.0) {
                    end.1 = word_edge(cells, end.1, true);
                }
            }
        }
        Some((start, end))
    }

    /// Is view cell `(view_row, col)` inside the selection?
    pub fn is_selected(&self, view_row: usize, col: usize) -> bool {
        let Some((start, end)) = self.selection_bounds() else { return false };
        let point = (self.view_line_number(view_row), col);
        start <= point && point <= end
    }

    /// The selected text. Soft-wrapped rows are joined without a line
    /// break (copying a long wrapped command gives back one line); real
    /// line ends become `\n`, with trailing spaces trimmed.
    pub fn selection_text(&self) -> Option<String> {
        let (start, end) = self.selection_bounds()?;
        let mut out = String::new();
        for line in start.0..=end.0 {
            let Some((cells, wrapped)) = self.grid().line(line) else { continue };
            let from = if line == start.0 { start.1 } else { 0 };
            let to = if line == end.0 { end.1.min(cells.len().saturating_sub(1)) } else { cells.len().saturating_sub(1) };
            let mut text = String::new();
            if from < cells.len() {
                for cell in &cells[from..=to] {
                    if cell.width != 0 {
                        text.push_str(&cell.text);
                    }
                }
            }
            let continues = wrapped && line != end.0;
            if continues {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end_matches(' '));
                if line != end.0 {
                    out.push('\n');
                }
            }
        }
        Some(out)
    }

    // ---- OSC 52 -----------------------------------------------------------

    /// Take the clipboard writes programs have asked for since last time.
    pub fn take_clipboard_requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.clipboard_requests)
    }

    /// Render the visible screen as plain text lines (no styling), useful
    /// for tests and simple debugging/snapshotting.
    pub fn plain_text(&self) -> Vec<String> {
        let g = self.grid();
        (0..g.rows)
            .map(|r| {
                let mut s = String::new();
                for c in g.row(r) {
                    if c.width == 0 {
                        continue;
                    }
                    s.push_str(&c.text);
                }
                s.trim_end_matches(' ').to_string()
            })
            .collect()
    }

    /// Resize both screens. The primary screen re-wraps its text to the
    /// new width (see `Grid::reflow`) and keeps the cursor's line on
    /// screen; the alternate screen is just cut or padded, because the
    /// full-screen program using it redraws itself when told the new size.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if cols == self.cols() && rows == self.rows() {
            return;
        }
        if self.using_alternate {
            // The primary screen's cursor is the one saved on entering the
            // alternate screen (DECSET 1049); move it along with the text.
            let saved = self.saved_cursor.map(|sc| (sc.col, sc.row, false)).unwrap_or((0, 0, false));
            let (c, r, _) = self.primary.reflow(cols, rows, saved);
            if let Some(sc) = self.saved_cursor.as_mut() {
                sc.col = c;
                sc.row = r;
            }
            self.alternate.resize(cols, rows, Style::default());
            self.cursor_col = self.cursor_col.min(cols - 1);
            self.cursor_row = self.cursor_row.min(rows - 1);
            self.wrap_pending = false;
        } else {
            let (c, r, pending) = self.primary.reflow(cols, rows, (self.cursor_col, self.cursor_row, self.wrap_pending));
            self.cursor_col = c;
            self.cursor_row = r;
            self.wrap_pending = pending;
            self.alternate.resize(cols, rows, Style::default());
        }
        self.view_offset = 0;
        self.selection = None;
        self.input_start = None;
        self.scroll_top = 0;
        self.scroll_bottom = rows.saturating_sub(1);
    }

    fn effective_top(&self) -> usize {
        if self.origin_mode { self.scroll_top } else { 0 }
    }

    #[allow(dead_code)] // symmetric with effective_top(); used by future origin-mode-aware handlers
    fn effective_bottom(&self) -> usize {
        if self.origin_mode { self.scroll_bottom } else { self.grid().rows - 1 }
    }

    fn move_cursor_to(&mut self, col: usize, row: usize) {
        let cols = self.cols();
        let rows = self.rows();
        self.cursor_col = col.min(cols.saturating_sub(1));
        self.cursor_row = row.min(rows.saturating_sub(1));
        self.wrap_pending = false;
    }

    pub(crate) fn newline(&mut self) {
        if self.cursor_row == self.scroll_bottom {
            let (top, bottom) = (self.scroll_top, self.scroll_bottom);
            let style = self.style;
            let save = bottom == self.grid().rows - 1 && !self.using_alternate;
            self.grid_mut().scroll_up(top, bottom, 1, style, save);
        } else if self.cursor_row < self.grid().rows - 1 {
            self.cursor_row += 1;
        }
        self.wrap_pending = false;
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == self.scroll_top {
            let (top, bottom) = (self.scroll_top, self.scroll_bottom);
            let style = self.style;
            self.grid_mut().scroll_down(top, bottom, 1, style);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
        self.wrap_pending = false;
    }

    fn put_char(&mut self, ch: char) {
        let width = UnicodeWidthChar::width(ch).unwrap_or(1) as u8;
        let cols = self.cols();
        if width == 0 {
            self.combine(ch);
            return;
        }

        if self.wrap_pending {
            if self.autowrap {
                let row = self.cursor_row;
                self.grid_mut().set_wrapped(row, true);
                self.cursor_col = 0;
                self.newline();
            }
            self.wrap_pending = false;
        }

        if self.cursor_col + (width as usize) > cols {
            if self.autowrap {
                let row = self.cursor_row;
                self.grid_mut().set_wrapped(row, true);
                self.cursor_col = 0;
                self.newline();
            } else {
                self.cursor_col = cols.saturating_sub(width as usize);
            }
        }

        if self.insert_mode {
            self.shift_right_from_cursor(width as usize);
        }

        let style = Style { link: self.link, ..self.style };
        let col = self.cursor_col;
        let row = self.cursor_row;
        self.grid_mut().set(col, row, Cell { text: ch.to_string(), style, width, picture: None });
        if width == 2 && col + 1 < cols {
            self.grid_mut().set(col + 1, row, Cell::placeholder(style));
        }

        if col + (width as usize) >= cols {
            self.cursor_col = cols.saturating_sub(1);
            self.wrap_pending = true;
        } else {
            self.cursor_col += width as usize;
        }
    }

    /// A mark that takes no room of its own (an accent, an Arabic or Urdu
    /// vowel sign, a joiner) belongs to the character before it.
    fn combine(&mut self, ch: char) {
        let row = self.cursor_row;
        let mut col = if self.wrap_pending { self.cursor_col } else { self.cursor_col.saturating_sub(1) };
        if self.cursor_col == 0 && !self.wrap_pending {
            return;
        }
        if self.grid().get(col, row).width == 0 {
            col = col.saturating_sub(1);
        }
        let cell = self.grid_mut().get_mut(col, row);
        // A stack of hundreds of marks is only ever an attack on renderers.
        if cell.text.chars().count() < 12 {
            cell.text.push(ch);
        }
    }

    fn shift_right_from_cursor(&mut self, n: usize) {
        let cols = self.cols();
        let row = self.cursor_row;
        let col = self.cursor_col;
        let style = self.style;
        for _ in 0..n {
            let mut i = cols - 1;
            while i > col {
                let prev = self.grid().get(i - 1, row).clone();
                self.grid_mut().set(i, row, prev);
                i -= 1;
            }
            self.grid_mut().set(col, row, Cell::blank_with_style(style));
        }
    }

    fn erase_in_display(&mut self, mode: u16) {
        let style = self.style;
        let (row, col) = (self.cursor_row, self.cursor_col);
        let rows = self.rows();
        let cols = self.cols();
        match mode {
            0 => {
                self.erase_in_line_from(col, row, style);
                for r in row + 1..rows {
                    self.grid_mut().clear_row(r, style);
                }
            }
            1 => {
                for r in 0..row {
                    self.grid_mut().clear_row(r, style);
                }
                for c in 0..=col.min(cols.saturating_sub(1)) {
                    self.grid_mut().set(c, row, Cell::blank_with_style(style));
                }
            }
            2 | 3 => {
                for r in 0..rows {
                    self.grid_mut().clear_row(r, style);
                }
                if mode == 3 {
                    self.grid_mut().clear_scrollback();
                    self.view_offset = 0;
                }
            }
            _ => {}
        }
    }

    fn erase_in_line_from(&mut self, col: usize, row: usize, style: Style) {
        let cols = self.cols();
        for c in col..cols {
            self.grid_mut().set(c, row, Cell::blank_with_style(style));
        }
    }

    fn erase_in_line(&mut self, mode: u16) {
        let style = self.style;
        let (row, col) = (self.cursor_row, self.cursor_col);
        let cols = self.cols();
        match mode {
            0 => self.erase_in_line_from(col, row, style),
            1 => {
                for c in 0..=col.min(cols.saturating_sub(1)) {
                    self.grid_mut().set(c, row, Cell::blank_with_style(style));
                }
            }
            2 => self.grid_mut().clear_row(row, style),
            _ => {}
        }
    }

    fn apply_sgr(&mut self, csi: &CsiEvent) {
        let mut it = csi.iter();
        while let Some(p) = it.next() {
            let code = p.first().copied().unwrap_or(0);
            match code {
                0 => self.style.reset(),
                1 => self.style.bold = true,
                2 => self.style.faint = true,
                3 => self.style.italic = true,
                4 => self.style.underline = true,
                21 => self.style.double_underline = true,
                5 | 6 => self.style.blink = true,
                7 => self.style.reverse = true,
                8 => self.style.hidden = true,
                9 => self.style.strikethrough = true,
                22 => {
                    self.style.bold = false;
                    self.style.faint = false;
                }
                23 => self.style.italic = false,
                24 => {
                    self.style.underline = false;
                    self.style.double_underline = false;
                }
                25 => self.style.blink = false,
                27 => self.style.reverse = false,
                28 => self.style.hidden = false,
                29 => self.style.strikethrough = false,
                30..=37 => self.style.fg = Color::Indexed((code - 30) as u8),
                38 => {
                    if let Some(c) = parse_extended_color(&mut it) {
                        self.style.fg = c;
                    }
                }
                39 => self.style.fg = Color::Default,
                40..=47 => self.style.bg = Color::Indexed((code - 40) as u8),
                48 => {
                    if let Some(c) = parse_extended_color(&mut it) {
                        self.style.bg = c;
                    }
                }
                49 => self.style.bg = Color::Default,
                90..=97 => self.style.fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => self.style.bg = Color::Indexed((code - 100 + 8) as u8),
                _ => {}
            }
        }
    }

    fn set_mode(&mut self, csi: &CsiEvent, enable: bool) {
        let private = csi.is_private();
        for p in csi.iter() {
            let code = p.first().copied().unwrap_or(0);
            if private {
                match code {
                    1 => self.application_cursor_keys = enable,
                    3 => { /* 132/80 column mode: not implemented, ignore */ }
                    6 => self.origin_mode = enable,
                    7 => self.autowrap = enable,
                    12 => self.cursor_blink = enable,
                    25 => self.cursor_visible = enable,
                    1000 => self.mouse_reporting = if enable { MouseMode::Normal } else { MouseMode::Off },
                    1002 => self.mouse_reporting = if enable { MouseMode::ButtonEvent } else { MouseMode::Off },
                    1003 => self.mouse_reporting = if enable { MouseMode::AnyEvent } else { MouseMode::Off },
                    9 => self.mouse_reporting = if enable { MouseMode::X10 } else { MouseMode::Off },
                    1006 => self.mouse_sgr = enable,
                    1049 | 47 | 1047 => self.set_alternate_screen(enable, code == 1049),
                    2004 => self.bracketed_paste = enable,
                    2026 => self.synchronized_output = enable,
                    _ => {}
                }
            } else if code == 4 {
                self.insert_mode = enable;
            }
        }
    }

    fn set_alternate_screen(&mut self, enable: bool, save_cursor: bool) {
        if enable != self.using_alternate {
            self.selection = None;
            self.view_offset = 0;
        }
        if enable && !self.using_alternate {
            if save_cursor {
                self.saved_cursor = Some(SavedCursor { col: self.cursor_col, row: self.cursor_row, style: self.style });
            }
            self.using_alternate = true;
            let (cols, rows) = (self.alternate.cols, self.alternate.rows);
            self.alternate = Grid::new(cols, rows);
            self.alternate.scrollback_limit = 0;
            self.cursor_col = 0;
            self.cursor_row = 0;
        } else if !enable && self.using_alternate {
            self.using_alternate = false;
            if save_cursor {
                if let Some(sc) = self.saved_cursor.take() {
                    self.cursor_col = sc.col;
                    self.cursor_row = sc.row;
                    self.style = sc.style;
                }
            }
        }
        self.wrap_pending = false;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.bell_count += 1,
            0x08 => {
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                }
                self.wrap_pending = false;
            }
            0x09 => {
                let cols = self.cols();
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next_tab.min(cols.saturating_sub(1));
                self.wrap_pending = false;
            }
            0x0A..=0x0C => self.newline(),
            0x0D => {
                self.cursor_col = 0;
                self.wrap_pending = false;
            }
            _ => {}
        }
    }

    /// Give what's printed next a link, or none for an empty address.
    fn set_link(&mut self, address: String) {
        const KEPT: usize = 8192;
        self.link = 0;
        if address.is_empty() || address.len() > 4096 || address.chars().any(char::is_control) {
            return;
        }
        if self.links.back() != Some(&address) {
            self.links.push_back(address);
        }
        if self.links.len() > KEPT {
            self.links.pop_front();
            self.first_link = self.first_link.saturating_add(1);
        }
        self.link = self.first_link.saturating_add(self.links.len() as u32 - 1);
    }

    /// The address behind a cell's `Style::link`, while it's still kept.
    pub fn link(&self, number: u32) -> Option<&str> {
        self.links.get(number.checked_sub(self.first_link)? as usize).map(String::as_str)
    }

    fn osc_dispatch(&mut self, osc: &ut_ansi::OscEvent) {
        match osc.kind() {
            Some("0") | Some("2") => {
                if let Some(text) = osc.field(0) {
                    self.title = text;
                }
            }
            Some("1") => {
                if let Some(text) = osc.field(0) {
                    self.icon_name = text;
                }
            }
            Some("7") => {
                if let Some(text) = osc.field(0) {
                    self.reported_cwd = Some(text);
                }
            }
            Some("8") => {
                // The address may hold `;` itself, which the parser split at.
                let address: Vec<String> = (1..osc.params.len().saturating_sub(1)).filter_map(|i| osc.field(i)).collect();
                self.set_link(address.join(";"));
            }
            Some("52") => {
                // OSC 52 ; <targets> ; <base64>. "?" is a read request:
                // deliberately ignored (see `clipboard_requests`).
                if let Some(data) = osc.field(1) {
                    if data != "?" {
                        if let Some(bytes) = crate::base64::decode(data.trim()) {
                            if self.clipboard_requests.len() < 16 {
                                self.clipboard_requests.push(String::from_utf8_lossy(&bytes).into_owned());
                            }
                        }
                    }
                }
            }
            Some("133") => self.shell_mark(osc),
            Some("633") if osc.field(0).as_deref() == Some("E") => {
                if let Some(text) = osc.field(1) {
                    self.blocks.command_text(unescape(&text));
                }
            }
            Some(kind @ ("10" | "11")) if osc.field(0).as_deref() == Some("?") => {
                let (r, g, b) = if kind == "10" { self.default_colors.0 } else { self.default_colors.1 };
                self.reply(&format!("\x1b]{kind};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x1b\\"));
            }
            _ => {}
        }
    }

    /// OSC 133: see `blocks`. Marks from inside a full-screen program (tmux
    /// passes on those of the shells in it) would point at the wrong rows.
    fn shell_mark(&mut self, osc: &ut_ansi::OscEvent) {
        if self.using_alternate {
            return;
        }
        let row = self.cursor_row;
        match osc.field(0).as_deref() {
            Some("A") => {
                let id = self.blocks.prompt();
                self.primary.mark_prompt(row, id);
                self.input_start = None;
            }
            Some("B") => self.input_start = Some((self.primary.lines_pushed() + row as u64, self.cursor_col)),
            Some("C") => {
                let on_screen = self.command_line();
                let directory = self.reported_cwd.clone();
                if let Some(id) = self.blocks.start(on_screen, directory) {
                    self.primary.mark_output(row, id);
                }
                self.input_start = None;
            }
            Some("D") => self.blocks.finish(osc.field(1).and_then(|s| s.parse().ok())),
            _ => {}
        }
    }

    /// Questions about the terminal itself. Every answer has a fixed shape
    /// that can't be read as a typed command.
    fn answer(&mut self, csi: &CsiEvent) {
        let kind = csi.intermediates.first().copied();
        match (csi.action, kind) {
            ('c', None) if csi.param_or(0, 0) == 0 => self.reply(if self.cell_pixels().is_some() { "\x1b[?62;4;22c" } else { "\x1b[?62;22c" }),
            ('t', None) => {
                let (cols, rows) = (self.cols(), self.rows());
                match (csi.param_or(0, 0), self.cell_pixels()) {
                    (14, Some((w, h))) => self.reply(&format!("\x1b[4;{};{}t", rows * usize::from(h), cols * usize::from(w))),
                    (16, Some((w, h))) => self.reply(&format!("\x1b[6;{h};{w}t")),
                    (18, _) => self.reply(&format!("\x1b[8;{rows};{cols}t")),
                    _ => {}
                }
            }
            // How many colours and how large a Sixel picture may be.
            ('S', Some(b'?')) if self.cell_pixels().is_some() => match csi.param_or(0, 0) {
                1 => self.reply("\x1b[?1;0;1024S"),
                2 => self.reply("\x1b[?2;0;4096;4096S"),
                _ => {}
            },
            ('c', Some(b'>')) => self.reply("\x1b[>1;10;0c"),
            ('n', None) => match csi.param_or(0, 0) {
                5 => self.reply("\x1b[0n"),
                6 => {
                    let row = self.cursor_row - self.effective_top().min(self.cursor_row) + 1;
                    let text = format!("\x1b[{};{}R", row, self.cursor_col + 1);
                    self.reply(&text);
                }
                _ => {}
            },
            ('q', Some(b'>')) => self.reply("\x1bP>|Zohara Terminal\x1b\\"),
            ('p', Some(b'?')) if csi.intermediates.contains(&b'$') => {
                let mode = csi.param_or(0, 0);
                let on = |v: bool| if v { 1 } else { 2 };
                let state = match mode {
                    1 => on(self.application_cursor_keys),
                    6 => on(self.origin_mode),
                    7 => on(self.autowrap),
                    25 => on(self.cursor_visible),
                    1000 => on(self.mouse_reporting == MouseMode::Normal),
                    1002 => on(self.mouse_reporting == MouseMode::ButtonEvent),
                    1003 => on(self.mouse_reporting == MouseMode::AnyEvent),
                    1006 => on(self.mouse_sgr),
                    1049 => on(self.using_alternate),
                    2004 => on(self.bracketed_paste),
                    2026 => on(self.synchronized_output),
                    _ => 0,
                };
                self.reply(&format!("\x1b[?{mode};{state}$y"));
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, csi: &CsiEvent) {
        let action = csi.action;
        // Sequences with a marker (`>`, `<`, `=`, `$`) share letters with
        // ordinary ones but mean something else; only the private mode
        // switches and the cursor shape are handled below.
        let marked = csi.intermediates.iter().any(|b| matches!(b, b'>' | b'<' | b'=' | b'$'));
        let private_other = csi.is_private() && !matches!(action, 'h' | 'l' | 'J' | 'K');
        if marked || private_other || matches!(action, 'c' | 'n' | 't') {
            self.answer(csi);
            return;
        }
        let n = |default: u16| csi.param_or(0, default);
        match action {
            'A' => self.move_cursor_to(self.cursor_col, self.cursor_row.saturating_sub(n(1) as usize)),
            'B' | 'e' => self.move_cursor_to(self.cursor_col, self.cursor_row + n(1) as usize),
            'C' | 'a' => self.move_cursor_to(self.cursor_col + n(1) as usize, self.cursor_row),
            'D' => self.move_cursor_to(self.cursor_col.saturating_sub(n(1) as usize), self.cursor_row),
            'E' => self.move_cursor_to(0, self.cursor_row + n(1) as usize),
            'F' => self.move_cursor_to(0, self.cursor_row.saturating_sub(n(1) as usize)),
            'G' | '`' => self.move_cursor_to(n(1) as usize - 1, self.cursor_row),
            'H' | 'f' => {
                let row = csi.param_or(0, 1) as usize - 1;
                let col = csi.param_or(1, 1) as usize - 1;
                let base = self.effective_top();
                self.move_cursor_to(col, base + row);
            }
            'd' => {
                let base = self.effective_top();
                self.move_cursor_to(self.cursor_col, base + n(1) as usize - 1);
            }
            'J' => self.erase_in_display(csi.param_or(0, 0)),
            'K' => self.erase_in_line(csi.param_or(0, 0)),
            'L' => {
                let (top, bottom) = (self.cursor_row, self.scroll_bottom);
                let style = self.style;
                self.grid_mut().scroll_down(top, bottom, n(1) as usize, style);
            }
            'M' => {
                let (top, bottom) = (self.cursor_row, self.scroll_bottom);
                let style = self.style;
                self.grid_mut().scroll_up(top, bottom, n(1) as usize, style, false);
            }
            '@' => {
                self.shift_right_from_cursor(n(1) as usize);
            }
            'P' => {
                let count = n(1) as usize;
                let cols = self.cols();
                let row = self.cursor_row;
                let col = self.cursor_col;
                let style = self.style;
                for c in col..cols {
                    let src = c + count;
                    let cell = if src < cols { self.grid().get(src, row).clone() } else { Cell::blank_with_style(style) };
                    self.grid_mut().set(c, row, cell);
                }
            }
            'X' => {
                let count = n(1) as usize;
                let cols = self.cols();
                let row = self.cursor_row;
                let style = self.style;
                for c in self.cursor_col..(self.cursor_col + count).min(cols) {
                    self.grid_mut().set(c, row, Cell::blank_with_style(style));
                }
            }
            'S' => {
                let (top, bottom) = (self.scroll_top, self.scroll_bottom);
                let style = self.style;
                self.grid_mut().scroll_up(top, bottom, n(1) as usize, style, false);
            }
            'T' => {
                let (top, bottom) = (self.scroll_top, self.scroll_bottom);
                let style = self.style;
                self.grid_mut().scroll_down(top, bottom, n(1) as usize, style);
            }
            'm' => self.apply_sgr(csi),
            'h' => self.set_mode(csi, true),
            'l' => self.set_mode(csi, false),
            'r' => {
                let rows = self.rows();
                let top = csi.param_or(0, 1) as usize - 1;
                let bottom = csi.param_or(1, rows as u16) as usize - 1;
                if top < bottom && bottom < rows {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = rows - 1;
                }
                self.move_cursor_to(0, self.effective_top());
            }
            's' => {
                self.saved_cursor = Some(SavedCursor { col: self.cursor_col, row: self.cursor_row, style: self.style });
            }
            'u' => {
                if let Some(sc) = self.saved_cursor {
                    self.cursor_col = sc.col;
                    self.cursor_row = sc.row;
                    self.style = sc.style;
                    self.wrap_pending = false;
                }
            }
            'q' if csi.has_space_intermediate() => {
                (self.cursor_shape, self.cursor_blink) = match n(0) {
                    0 => self.default_cursor,
                    1 => (CursorShape::Block, true),
                    2 => (CursorShape::Block, false),
                    3 => (CursorShape::Underline, true),
                    4 => (CursorShape::Underline, false),
                    5 => (CursorShape::Bar, true),
                    6 => (CursorShape::Bar, false),
                    _ => (self.cursor_shape, self.cursor_blink),
                };
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        match (intermediates.first(), byte) {
            (None, b'D') => self.newline(),
            (None, b'M') => self.reverse_index(),
            (None, b'E') => {
                self.cursor_col = 0;
                self.newline();
            }
            (None, b'7') => {
                self.saved_cursor = Some(SavedCursor { col: self.cursor_col, row: self.cursor_row, style: self.style });
            }
            (None, b'8') => {
                if let Some(sc) = self.saved_cursor {
                    self.cursor_col = sc.col;
                    self.cursor_row = sc.row;
                    self.style = sc.style;
                    self.wrap_pending = false;
                }
            }
            (None, b'c') => {
                let (cols, rows) = (self.cols(), self.rows());
                let (limit, colors, blocks) = (self.primary.scrollback_limit, self.default_colors, std::mem::take(&mut self.blocks));
                let cursor = self.default_cursor;
                let cell = self.pictures.cell;
                *self = Terminal::new(cols, rows);
                self.primary.scrollback_limit = limit;
                self.default_colors = colors;
                self.pictures.cell = cell;
                self.default_cursor = cursor;
                (self.cursor_shape, self.cursor_blink) = cursor;
                self.blocks = blocks;
            }
            _ => {}
        }
    }
}

fn parse_extended_color<'a, I>(it: &mut I) -> Option<Color>
where
    I: Iterator<Item = &'a [u16]>,
{
    let kind = it.next()?.first().copied()?;
    match kind {
        5 => {
            let idx = it.next()?.first().copied()?;
            Some(Color::Indexed(idx as u8))
        }
        2 => {
            let r = it.next()?.first().copied()? as u8;
            let g = it.next()?.first().copied()? as u8;
            let b = it.next()?.first().copied()? as u8;
            Some(Color::Rgb(r, g, b))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_plain_text() {
        let mut s = Terminal::new(10, 3);
        s.feed(b"hello");
        assert_eq!(s.plain_text()[0], "hello");
        assert_eq!(s.cursor_col, 5);
    }

    #[test]
    fn handles_newline_and_carriage_return() {
        let mut s = Terminal::new(10, 3);
        s.feed(b"a\r\nb");
        assert_eq!(s.plain_text()[0], "a");
        assert_eq!(s.plain_text()[1], "b");
    }

    #[test]
    fn autowraps_at_right_margin() {
        let mut s = Terminal::new(5, 3);
        s.feed(b"abcdef");
        assert_eq!(s.plain_text()[0], "abcde");
        assert_eq!(s.plain_text()[1], "f");
    }

    #[test]
    fn cursor_movement_csi() {
        let mut s = Terminal::new(10, 5);
        s.feed(b"\x1b[3;5Hx");
        assert_eq!(s.plain_text()[2].chars().nth(4), Some('x'));
    }

    #[test]
    fn erase_in_line() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"hello\x1b[3G\x1b[K");
        assert_eq!(s.plain_text()[0], "he");
    }

    #[test]
    fn erase_in_display_full() {
        let mut s = Terminal::new(5, 2);
        s.feed(b"abcde12345\x1b[2J");
        assert_eq!(s.plain_text(), vec!["".to_string(), "".to_string()]);
    }

    #[test]
    fn sgr_colors_applied() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b[31mred\x1b[0m");
        let g = s.grid();
        assert_eq!(g.get(0, 0).style.fg, Color::Indexed(1));
        assert_eq!(g.get(3, 0).style.fg, Color::Default);
    }

    #[test]
    fn sgr_true_color() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b[38;2;10;20;30mX");
        assert_eq!(s.grid().get(0, 0).style.fg, Color::Rgb(10, 20, 30));
    }

    #[test]
    fn sgr_256_color() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b[48;5;200mX");
        assert_eq!(s.grid().get(0, 0).style.bg, Color::Indexed(200));
    }

    #[test]
    fn bold_and_reset() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b[1mB\x1b[22mN");
        assert!(s.grid().get(0, 0).style.bold);
        assert!(!s.grid().get(1, 0).style.bold);
    }

    #[test]
    fn alternate_screen_switch_preserves_primary() {
        let mut s = Terminal::new(10, 2);
        s.feed(b"primary");
        s.feed(b"\x1b[?1049h");
        assert!(s.is_alternate_screen());
        s.feed(b"alt");
        assert_eq!(s.plain_text()[0], "alt");
        s.feed(b"\x1b[?1049l");
        assert!(!s.is_alternate_screen());
        assert_eq!(s.plain_text()[0], "primary");
    }

    #[test]
    fn bracketed_paste_mode_toggle() {
        let mut s = Terminal::new(10, 1);
        assert!(!s.bracketed_paste);
        s.feed(b"\x1b[?2004h");
        assert!(s.bracketed_paste);
        s.feed(b"\x1b[?2004l");
        assert!(!s.bracketed_paste);
    }

    #[test]
    fn mouse_reporting_mode() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b[?1000h");
        assert_eq!(s.mouse_reporting, MouseMode::Normal);
        s.feed(b"\x1b[?1000l");
        assert_eq!(s.mouse_reporting, MouseMode::Off);
    }

    #[test]
    fn osc_title_sets_title() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b]0;My Title\x07");
        assert_eq!(s.title, "My Title");
    }

    #[test]
    fn text_keeps_the_link_a_program_gave_it() {
        let mut t = Terminal::new(20, 3);
        t.feed(b"a\x1b]8;id=1;https://x.org/?a;b\x1b\\li\x1b[0mnk\x1b]8;;\x07 z\r\n");
        let at = |t: &Terminal, row: usize, c: usize| t.link(t.view_row(row)[c].style.link).map(str::to_string);
        assert_eq!(at(&t, 0, 0), None);
        for c in 1..=4 {
            assert_eq!(at(&t, 0, c).as_deref(), Some("https://x.org/?a;b"), "column {c}");
        }
        assert_eq!(at(&t, 0, 5), None);
        // Old addresses are let go; a cell never gets someone else's.
        t.feed(b"\x1b]8;;first\x07A");
        for i in 0..9000 {
            t.feed(format!("\x1b]8;;n{i}\x07").as_bytes());
        }
        t.feed(b"B");
        assert_eq!(at(&t, 1, 0), None);
        assert_eq!(at(&t, 1, 1).as_deref(), Some("n8999"));
    }

    #[test]
    fn osc7_directory_tracking() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"\x1b]7;file://host/home/user\x07");
        assert_eq!(s.reported_cwd.as_deref(), Some("file://host/home/user"));
    }

    #[test]
    fn wide_character_takes_two_columns() {
        let mut s = Terminal::new(10, 1);
        s.feed("\u{4e2d}".as_bytes()); // CJK wide char
        assert_eq!(s.cursor_col, 2);
        assert_eq!(s.grid().get(1, 0).width, 0);
    }

    #[test]
    fn scroll_region_confines_scroll() {
        let mut s = Terminal::new(5, 5);
        s.feed(b"\x1b[2;4r"); // rows 2..4 scrollable
        s.feed(b"\x1b[5;1Hbotom"); // write outside region, shouldn't scroll region
        assert_eq!(s.plain_text()[4], "botom");
    }

    #[test]
    fn scrollback_grows_on_primary_scroll() {
        let mut s = Terminal::new(5, 2);
        s.feed(b"line1\r\nline2\r\nline3");
        assert_eq!(s.grid().total_scrollback_lines(), 1);
    }

    #[test]
    fn insert_mode_shifts_existing_text() {
        let mut s = Terminal::new(10, 1);
        s.feed(b"world");
        s.feed(b"\x1b[1G\x1b[4h"); // move to col 1, enable insert mode
        s.feed(b"hi ");
        assert_eq!(s.plain_text()[0], "hi world");
    }

    #[test]
    fn resize_preserves_top_left() {
        let mut s = Terminal::new(5, 2);
        s.feed(b"ab\r\ncd");
        s.resize(3, 3);
        assert_eq!(s.plain_text()[0], "ab");
        assert_eq!(s.plain_text()[1], "cd");
    }

    #[test]
    fn cursor_save_restore_dec() {
        let mut s = Terminal::new(10, 3);
        s.feed(b"\x1b[2;2H\x1b7");
        s.feed(b"\x1b[5;5H\x1b8");
        assert_eq!((s.cursor_col, s.cursor_row), (1, 1));
    }

    #[test]
    fn reverse_index_scrolls_down_at_top() {
        let mut s = Terminal::new(5, 3);
        s.feed(b"a\r\nb\r\nc");
        s.feed(b"\x1b[1;1H\x1bM"); // RI at top row
        assert_eq!(s.plain_text()[1], "a");
    }

    #[test]
    fn apply_accepts_externally_sourced_events() {
        // Demonstrates the point of the ut-ansi/ut-grid split: events don't
        // have to come from this terminal's own parser.
        let mut parser = AnsiParser::new();
        let events = parser.feed(b"hi\x1b[1m!");
        let mut s = Terminal::new(10, 1);
        for e in &events {
            s.apply(e);
        }
        assert_eq!(s.plain_text()[0], "hi!");
        assert!(s.grid().get(2, 0).style.bold);
    }

    // ---- Re-wrap on resize ------------------------------------------------

    fn view_text(t: &Terminal, row: usize) -> String {
        t.view_row(row).iter().filter(|c| c.width != 0).map(|c| c.text.as_str()).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn soft_wrapped_line_rejoins_when_widened() {
        let mut s = Terminal::new(5, 3);
        s.feed(b"abcdefgh");
        assert!(s.grid().is_wrapped(0));
        s.resize(10, 3);
        assert_eq!(s.plain_text()[0], "abcdefgh");
        assert_eq!(s.plain_text()[1], "");
        assert_eq!((s.cursor_col, s.cursor_row), (8, 0));
    }

    #[test]
    fn long_line_rewraps_when_narrowed() {
        let mut s = Terminal::new(10, 3);
        s.feed(b"abcdefgh");
        s.resize(4, 3);
        assert_eq!(s.plain_text()[0], "abcd");
        assert_eq!(s.plain_text()[1], "efgh");
        // Cursor followed the text: it sat after 'h'.
        assert_eq!((s.cursor_col, s.cursor_row, s.wrap_pending), (3, 1, true));
        // Typing continues where it was.
        s.feed(b"\r\nZ");
        assert_eq!(s.plain_text()[2], "Z");
    }

    #[test]
    fn hard_line_breaks_are_kept() {
        let mut s = Terminal::new(10, 4);
        s.feed(b"ab\r\ncd\r\n");
        s.resize(3, 4);
        assert_eq!(s.plain_text()[0], "ab");
        assert_eq!(s.plain_text()[1], "cd");
        s.resize(20, 4);
        assert_eq!(s.plain_text()[0], "ab");
        assert_eq!(s.plain_text()[1], "cd");
    }

    #[test]
    fn narrowing_never_splits_a_wide_char() {
        let mut s = Terminal::new(10, 3);
        s.feed("ab界c".as_bytes()); // 界 takes columns 2-3
        s.resize(3, 3);
        assert_eq!(s.plain_text()[0], "ab");
        assert_eq!(s.plain_text()[1], "界c");
    }

    #[test]
    fn shrinking_height_moves_top_lines_into_scrollback() {
        let mut s = Terminal::new(10, 4);
        s.feed(b"one\r\ntwo\r\nthree\r\nfour");
        s.resize(10, 2);
        assert_eq!(s.plain_text()[0], "three");
        assert_eq!(s.plain_text()[1], "four");
        assert_eq!(s.grid().total_scrollback_lines(), 2);
        // Growing again shows them back.
        s.resize(10, 4);
        assert_eq!(s.plain_text()[0], "one");
        assert_eq!(s.plain_text()[3], "four");
    }

    #[test]
    fn alternate_screen_resize_reflows_the_primary_underneath() {
        let mut s = Terminal::new(5, 3);
        s.feed(b"abcdefg");
        s.feed(b"\x1b[?1049h");
        s.resize(10, 3);
        s.feed(b"\x1b[?1049l");
        assert_eq!(s.plain_text()[0], "abcdefg");
    }

    // ---- Scrolled-back view -------------------------------------------------

    #[test]
    fn view_scrolls_into_history_and_stays_pinned() {
        let mut s = Terminal::new(10, 2);
        s.feed(b"l1\r\nl2\r\nl3\r\nl4");
        assert_eq!(s.scrollback_len(), 2);
        s.scroll_view(1);
        assert_eq!(view_text(&s, 0), "l2");
        assert_eq!(view_text(&s, 1), "l3");
        assert_eq!(s.view_cursor(), None);
        // New output arrives; the view keeps showing the same lines.
        s.feed(b"\r\nl5");
        assert_eq!(view_text(&s, 0), "l2");
        s.scroll_view(100);
        assert_eq!(view_text(&s, 0), "l1");
        s.scroll_view_to_bottom();
        assert_eq!(view_text(&s, 1), "l5");
    }

    #[test]
    fn alternate_screen_has_no_view_history() {
        let mut s = Terminal::new(10, 2);
        s.feed(b"l1\r\nl2\r\nl3\x1b[?1049h");
        s.scroll_view(5);
        assert_eq!(s.view_offset(), 0);
    }

    // ---- Selection ----------------------------------------------------------

    #[test]
    fn selection_joins_soft_wraps_and_breaks_hard_lines() {
        let mut s = Terminal::new(4, 4);
        s.feed(b"abcdefg\r\nxy  ");
        s.start_selection(0, 1, SelectionKind::Simple);
        s.extend_selection(2, 3);
        assert_eq!(s.selection_text().unwrap(), "bcdefg\nxy");
        assert!(s.is_selected(1, 0));
        assert!(!s.is_selected(0, 0));
    }

    #[test]
    fn word_and_line_selection() {
        let mut s = Terminal::new(30, 2);
        s.feed(b"ls /usr/lib/foo.so now");
        s.start_selection(0, 6, SelectionKind::Word);
        assert_eq!(s.selection_text().unwrap(), "/usr/lib/foo.so");
        s.start_selection(0, 6, SelectionKind::Line);
        assert_eq!(s.selection_text().unwrap(), "ls /usr/lib/foo.so now");
    }

    #[test]
    fn selection_survives_scrolling_output() {
        let mut s = Terminal::new(10, 2);
        s.feed(b"keep\r\nx");
        s.start_selection(0, 0, SelectionKind::Line);
        s.feed(b"\r\ny\r\nz");
        assert_eq!(s.selection_text().unwrap(), "keep");
    }

    // ---- Mouse SGR and OSC 52 ---------------------------------------------

    #[test]
    fn sgr_mouse_mode_toggles() {
        let mut s = Terminal::new(10, 2);
        s.feed(b"\x1b[?1006h");
        assert!(s.mouse_sgr);
        s.feed(b"\x1b[?1006l");
        assert!(!s.mouse_sgr);
    }

    #[test]
    fn osc52_queues_writes_and_ignores_reads() {
        let mut s = Terminal::new(10, 2);
        let payload = crate::base64::encode("héllo".as_bytes());
        s.feed(format!("\x1b]52;c;{payload}\x07").as_bytes());
        s.feed(b"\x1b]52;c;?\x07");
        assert_eq!(s.take_clipboard_requests(), vec!["héllo".to_string()]);
        assert!(s.take_clipboard_requests().is_empty());
    }

    #[test]
    fn programs_get_answers() {
        let mut t = Terminal::new(20, 5);
        t.feed(b"ab\x1b[6n");
        assert_eq!(t.take_replies(), b"\x1b[1;3R");
        t.feed(b"\x1b[c\x1b[5n");
        assert_eq!(t.take_replies(), b"\x1b[?62;22c\x1b[0n");
        t.feed(b"\x1b[?2004h\x1b[?2004$p\x1b[?9999$p");
        assert_eq!(t.take_replies(), b"\x1b[?2004;1$y\x1b[?9999;0$y");
        t.default_colors = ((1, 2, 3), (255, 0, 16));
        t.feed(b"\x1b]11;?\x07");
        assert_eq!(t.take_replies(), b"\x1b]11;rgb:ffff/0000/1010\x1b\\");
        assert!(t.take_replies().is_empty());
    }

    #[test]
    fn marks_that_look_like_other_sequences_do_nothing() {
        let mut t = Terminal::new(10, 3);
        t.feed(b"x\x1b[>4;2m\x1b[=5u");
        t.feed(b"y");
        assert_eq!(t.grid().get(1, 0).style, Style::default());
        assert_eq!(t.plain_text()[0], "xy");
    }

    #[test]
    fn combining_marks_join_the_letter_before() {
        let mut t = Terminal::new(10, 2);
        t.feed("e\u{301}x".as_bytes());
        assert_eq!(t.grid().get(0, 0).text, "e\u{301}");
        assert_eq!(t.grid().get(1, 0).text, "x");
        t.feed("\r\n\u{628}\u{64e}".as_bytes());
        assert_eq!(t.grid().get(0, 1).text, "\u{628}\u{64e}");
        assert_eq!(t.cursor_col, 1);
    }

    fn run_two_commands(cols: usize) -> Terminal {
        let mut t = Terminal::new(cols, 6);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo hi\r\n\x1b]133;C\x07hi\r\n\x1b]133;D;0\x07");
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]633;E;false\x07\x1b]133;C\x07oh\r\nno\r\n\x1b]133;D;1\x07");
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls -l");
        t
    }

    #[test]
    fn commands_become_blocks() {
        let mut t = run_two_commands(30);
        let done = t.blocks.take_finished();
        assert_eq!(done.iter().map(|b| (b.command.as_str(), b.exit)).collect::<Vec<_>>(), [("echo hi", Some(0)), ("false", Some(1))]);
        let (from, to) = t.block_output(2).unwrap();
        assert_eq!(t.text_between(from, to), "oh\nno");
        assert_eq!(t.line_text(t.block_line(1).unwrap()), "$ echo hi");
    }

    #[test]
    fn the_command_line_is_read_as_shown() {
        let mut t = run_two_commands(30);
        assert_eq!(t.command_line().as_deref(), Some("ls -l"));
        // History recall: the shell erases the line and writes another.
        t.feed(b"\x1b[5D\x1b[Krm -rf /");
        assert_eq!(t.command_line().as_deref(), Some("rm -rf /"));
        assert_eq!(t.cursor_line_text(), "$ rm -rf /");
    }

    #[test]
    fn a_wrapped_command_line_is_read_whole() {
        let mut t = Terminal::new(10, 5);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo 1234567890 end");
        assert_eq!(t.command_line().as_deref(), Some("echo 1234567890 end"));
        assert_eq!(t.cursor_line_text(), "$ echo 1234567890 end");
    }

    #[test]
    fn blocks_survive_scrolling_and_resizing() {
        let mut t = run_two_commands(30);
        for i in 0..20 {
            t.feed(format!("\r\nline {i}").as_bytes());
        }
        t.resize(12, 5);
        let (from, to) = t.block_output(2).unwrap();
        assert_eq!(t.text_between(from, to), "oh\nno");
    }

    #[test]
    fn scrolling_to_a_line_shows_it() {
        let mut t = Terminal::new(10, 4);
        for i in 0..50 {
            t.feed(format!("l{i}\r\n").as_bytes());
        }
        let line = t.lines().iter().find(|(_, s)| s == "l7").unwrap().0;
        t.scroll_to_line(line);
        assert!((0..4).any(|r| t.view_line_number(r) == line));
        let before = t.view_offset();
        t.scroll_to_line(line);
        assert_eq!(t.view_offset(), before, "already on screen: don't jump");
    }

    #[test]
    fn a_reset_keeps_the_settings() {
        let mut t = Terminal::new(10, 4);
        t.set_scrollback_limit(77);
        t.feed(b"\x1bc");
        assert_eq!(t.primary.scrollback_limit, 77);
    }
}
