//! The cell grid: colors, styles, and a fixed-size 2D buffer of cells,
//! plus scrollback storage.

use std::collections::VecDeque;

/// A terminal color: the 16 ANSI colors, an indexed 256-color palette
/// entry, a 24-bit true color, or "use the default".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Text attributes set via SGR (`ESC [ ... m`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub underline: bool,
    pub double_underline: bool,
    pub blink: bool,
    pub reverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
    /// The link a program put on this text, for `Terminal::link`; 0 is none.
    pub link: u32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            faint: false,
            italic: false,
            underline: false,
            double_underline: false,
            blink: false,
            reverse: false,
            hidden: false,
            strikethrough: false,
            link: 0,
        }
    }
}

impl Style {
    /// Reset all attributes to defaults (SGR 0).
    pub fn reset(&mut self) {
        *self = Style::default();
    }
}

/// One cell in the grid: a display character (which may be a combined
/// grapheme's base char; combining marks are appended into `text` when the
/// cell holds more than a single `char`) plus its style and width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The visible text for this cell. Usually one `char`; may hold a base
    /// character plus trailing combining marks.
    pub text: String,
    pub style: Style,
    /// Terminal column width: 1 for normal/narrow, 2 for wide (CJK, many
    /// emoji). A wide character's second column is a zero-width placeholder
    /// cell with `width == 0` so the grid stays rectangular.
    pub width: u8,
    /// The part of a picture this cell shows instead of text.
    pub picture: Option<crate::Piece>,
}

impl Cell {
    pub fn blank() -> Self {
        Cell { text: " ".to_string(), style: Style::default(), width: 1, picture: None }
    }

    pub fn blank_with_style(style: Style) -> Self {
        Cell { text: " ".to_string(), style, width: 1, picture: None }
    }

    pub fn placeholder(style: Style) -> Self {
        Cell { text: String::new(), style, width: 0, picture: None }
    }

    pub fn is_blank(&self) -> bool {
        self.text == " " && self.width == 1 && self.picture.is_none()
    }
}

/// What's known about one row besides its cells. It travels with the row
/// through scrolling, scrollback and re-wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RowInfo {
    /// The text ran into the right margin and carries on in the next row.
    pub wrapped: bool,
    /// The number of the command block whose prompt starts on this row, 0 for none.
    pub prompt: u32,
    /// The number of the command block whose output starts on this row, 0 for none.
    pub output: u32,
}

/// A rectangular buffer of cells with attached scrollback.
///
/// Every row (on screen and in scrollback) carries a *wrapped* flag: `true`
/// when the row ended because text ran into the right margin and carried on
/// to the next row (DECAWM auto-wrap), `false` when it ended with a real
/// line break. That one bit is what lets [`Grid::reflow`] re-wrap text when
/// the window's width changes instead of chopping lines at the old width —
/// the same idea as Alacritty's `WRAPLINE` cell flag.
#[derive(Debug, Clone)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<Cell>,
    info: Vec<RowInfo>,
    scrollback: VecDeque<Vec<Cell>>,
    scrollback_info: VecDeque<RowInfo>,
    pub scrollback_limit: usize,
    /// Total rows ever pushed into scrollback (including ones since dropped
    /// off the front by `scrollback_limit`). Gives every line a stable
    /// absolute number — see [`Grid::first_line_number`] — so a scrolled-back
    /// view or a selection can stay pinned to the same text while new
    /// output keeps arriving underneath it.
    lines_pushed: u64,
}

impl Grid {
    pub fn new(cols: usize, rows: usize) -> Self {
        Grid {
            cols,
            rows,
            cells: vec![Cell::blank(); cols * rows],
            info: vec![RowInfo::default(); rows],
            scrollback: VecDeque::new(),
            scrollback_info: VecDeque::new(),
            scrollback_limit: 10_000,
            lines_pushed: 0,
        }
    }

    #[inline]
    fn idx(&self, col: usize, row: usize) -> usize {
        row * self.cols + col
    }

    pub fn get(&self, col: usize, row: usize) -> &Cell {
        &self.cells[self.idx(col, row)]
    }

    pub fn get_mut(&mut self, col: usize, row: usize) -> &mut Cell {
        let i = self.idx(col, row);
        &mut self.cells[i]
    }

    pub fn set(&mut self, col: usize, row: usize, cell: Cell) {
        let i = self.idx(col, row);
        self.cells[i] = cell;
    }

    pub fn row(&self, row: usize) -> &[Cell] {
        let start = row * self.cols;
        &self.cells[start..start + self.cols]
    }

    pub fn row_mut(&mut self, row: usize) -> &mut [Cell] {
        let start = row * self.cols;
        &mut self.cells[start..start + self.cols]
    }

    /// Whether on-screen `row` continues onto the next row (soft wrap).
    pub fn is_wrapped(&self, row: usize) -> bool {
        self.info.get(row).is_some_and(|i| i.wrapped)
    }

    pub fn set_wrapped(&mut self, row: usize, wrapped: bool) {
        if let Some(i) = self.info.get_mut(row) {
            i.wrapped = wrapped;
        }
    }

    /// Note that command block `block`'s prompt starts on this row.
    pub fn mark_prompt(&mut self, row: usize, block: u32) {
        if let Some(i) = self.info.get_mut(row) {
            i.prompt = block;
        }
    }

    /// Note that command block `block`'s output starts on this row.
    pub fn mark_output(&mut self, row: usize, block: u32) {
        if let Some(i) = self.info.get_mut(row) {
            i.output = block;
        }
    }

    /// Clear a full row to blanks with the given style (used for erase-with-bg).
    pub fn clear_row(&mut self, row: usize, style: Style) {
        for c in self.row_mut(row) {
            *c = Cell::blank_with_style(style);
        }
        self.info[row] = RowInfo::default();
    }

    fn push_scrollback(&mut self, row: Vec<Cell>, info: RowInfo) {
        if self.scrollback_limit == 0 {
            return;
        }
        self.scrollback.push_back(row);
        self.scrollback_info.push_back(info);
        self.lines_pushed += 1;
        while self.scrollback.len() > self.scrollback_limit {
            self.scrollback.pop_front();
            self.scrollback_info.pop_front();
        }
    }

    /// Scroll the region `[top, bottom]` (inclusive, 0-indexed) up by `n`
    /// lines, pushing lines that leave `top` into scrollback only when the
    /// region is the full grid (i.e. it's the primary screen's normal
    /// scroll, not a partial scroll-region shuffle).
    pub fn scroll_up(&mut self, top: usize, bottom: usize, n: usize, style: Style, save_to_scrollback: bool) {
        let n = n.min(bottom - top + 1);
        if save_to_scrollback && top == 0 {
            for r in 0..n {
                let row = self.row(r).to_vec();
                self.push_scrollback(row, self.info[r]);
            }
        }
        // Rotating moves the cells instead of copying them; with long
        // output this runs for every line, so it has to be cheap.
        let cols = self.cols;
        self.cells[top * cols..(bottom + 1) * cols].rotate_left(n * cols);
        self.info[top..=bottom].rotate_left(n);
        for r in bottom + 1 - n..=bottom {
            self.clear_row(r, style);
        }
    }

    /// Scroll the region down (used by RI / DL at top margin).
    pub fn scroll_down(&mut self, top: usize, bottom: usize, n: usize, style: Style) {
        let n = n.min(bottom - top + 1);
        let cols = self.cols;
        self.cells[top * cols..(bottom + 1) * cols].rotate_right(n * cols);
        self.info[top..=bottom].rotate_right(n);
        for r in top..top + n {
            self.clear_row(r, style);
        }
    }

    /// Resize the grid, preserving the top-left content where possible.
    /// No re-wrapping: this is for the alternate screen, whose full-screen
    /// programs (vim, htop, less) redraw themselves on SIGWINCH anyway. The
    /// primary screen uses [`Grid::reflow`].
    pub fn resize(&mut self, cols: usize, rows: usize, style: Style) {
        let mut new_cells = vec![Cell::blank_with_style(style); cols * rows];
        for r in 0..rows.min(self.rows) {
            for c in 0..cols.min(self.cols) {
                new_cells[r * cols + c] = self.get(c, r).clone();
            }
        }
        self.cells = new_cells;
        self.info.resize(rows, RowInfo::default());
        self.cols = cols;
        self.rows = rows;
    }

    pub fn total_scrollback_lines(&self) -> usize {
        self.scrollback.len()
    }

    /// One scrollback row, oldest first (`0` is the oldest line still kept).
    pub fn scrollback_row(&self, index: usize) -> Option<&[Cell]> {
        self.scrollback.get(index).map(|r| r.as_slice())
    }

    pub fn scrollback_row_wrapped(&self, index: usize) -> bool {
        self.scrollback_info.get(index).is_some_and(|i| i.wrapped)
    }

    /// Drop all scrollback (ED 3, "clear scrollback").
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.scrollback_info.clear();
    }

    /// Total rows ever pushed into scrollback — see the field docs.
    pub fn lines_pushed(&self) -> u64 {
        self.lines_pushed
    }

    /// The absolute line number of the oldest scrollback row still kept.
    /// Scrollback row `i` is line `first_line_number() + i`; on-screen row
    /// `r` is line `lines_pushed() + r`. Both stay fixed as new output
    /// scrolls in, which is what selections and the scrolled-back view are
    /// anchored to.
    pub fn first_line_number(&self) -> u64 {
        self.lines_pushed - self.scrollback.len() as u64
    }

    /// The row with absolute line number `line` (see
    /// [`Grid::first_line_number`]), whether it's in scrollback or on
    /// screen, plus its wrapped flag. `None` once it has dropped off the
    /// front of scrollback or is past the bottom of the screen.
    pub fn line(&self, line: u64) -> Option<(&[Cell], bool)> {
        self.line_info(line).map(|(cells, info)| (cells, info.wrapped))
    }

    /// Like [`Grid::line`], with everything known about the row.
    pub fn line_info(&self, line: u64) -> Option<(&[Cell], RowInfo)> {
        let first = self.first_line_number();
        if line < first {
            return None;
        }
        let idx = (line - first) as usize;
        if idx < self.scrollback.len() {
            return Some((&self.scrollback[idx], self.scrollback_info[idx]));
        }
        let r = idx - self.scrollback.len();
        if r < self.rows {
            Some((self.row(r), self.info[r]))
        } else {
            None
        }
    }

    /// Resize with re-wrapping, for the primary screen. `cursor` is
    /// `(col, row, wrap_pending)` before the resize; returns the cursor's
    /// new `(col, row)`.
    ///
    /// How it works:
    /// 1. Take every scrollback row plus the screen down to the last row
    ///    that holds anything (or the cursor, if that's lower). Blank rows
    ///    below that are dropped, so shrinking the window doesn't push the
    ///    prompt off the bottom.
    /// 2. If the width changed, join soft-wrapped rows back into whole
    ///    logical lines and split them again at the new width (a wide
    ///    character never gets split across two rows). The cursor's
    ///    position *within its logical line* is carried across, so it lands
    ///    on the same character it was on.
    /// 3. Fill the new screen from the bottom: rows above it go to
    ///    scrollback, and the cursor's row is always kept on screen.
    ///
    /// Returns the cursor's new `(col, row, wrap_pending)`.
    pub fn reflow(&mut self, new_cols: usize, new_rows: usize, cursor: (usize, usize, bool)) -> (usize, usize, bool) {
        let new_cols = new_cols.max(1);
        let new_rows = new_rows.max(1);
        let (cur_col, cur_row, wrap_pending) = cursor;
        let cur_row = cur_row.min(self.rows.saturating_sub(1));

        // 1. Gather physical rows (taking ownership — no cloning of a
        //    possibly 10,000-line scrollback on every window drag).
        let last_content = (0..self.rows).rev().find(|&r| !row_is_empty(self.row(r))).unwrap_or(0).max(cur_row);
        let sb_len = self.scrollback.len();
        let mut physical: Vec<(Vec<Cell>, RowInfo)> = Vec::with_capacity(sb_len + last_content + 1);
        let sb_cells = std::mem::take(&mut self.scrollback);
        let sb_info = std::mem::take(&mut self.scrollback_info);
        physical.extend(sb_cells.into_iter().zip(sb_info));
        let old_cols = self.cols;
        let mut cells = std::mem::take(&mut self.cells);
        for r in 0..=last_content.min(self.rows.saturating_sub(1)) {
            let row: Vec<Cell> = cells[r * old_cols..(r + 1) * old_cols].iter_mut().map(|c| std::mem::replace(c, Cell::placeholder(Style::default()))).collect();
            physical.push((row, self.info[r]));
        }
        let cursor_phys = sb_len + cur_row;
        // A picture in a narrower window is cut: wrapped around, its rows
        // would come apart.
        for (row, _) in physical.iter_mut().filter(|(row, _)| row.len() > new_cols && row.iter().any(|c| c.picture.is_some())) {
            row.truncate(new_cols);
        }

        // 2. Re-wrap if the width changed.
        let (rows_out, (cursor_r, cursor_c, pending)) = if new_cols == old_cols {
            (physical, (cursor_phys, cur_col.min(new_cols - 1), wrap_pending))
        } else {
            rewrap(physical, cursor_phys, cur_col + usize::from(wrap_pending), new_cols)
        };

        // 3. Fit vertically, keeping the cursor's row on screen.
        let total = rows_out.len();
        let start = total.saturating_sub(new_rows).min(cursor_r);
        let dropped_before = self.lines_pushed - sb_len as u64;
        self.cols = new_cols;
        self.rows = new_rows;
        self.cells = vec![Cell::blank(); new_cols * new_rows];
        self.info = vec![RowInfo::default(); new_rows];
        self.scrollback = VecDeque::new();
        self.scrollback_info = VecDeque::new();
        for (i, (mut row, info)) in rows_out.into_iter().enumerate() {
            row.resize(new_cols, Cell::blank());
            row.truncate(new_cols);
            if i < start {
                self.scrollback.push_back(row);
                self.scrollback_info.push_back(info);
            } else if i - start < new_rows {
                let r = i - start;
                self.cells[r * new_cols..(r + 1) * new_cols].clone_from_slice(&row);
                self.info[r] = info;
            }
        }
        while self.scrollback.len() > self.scrollback_limit {
            self.scrollback.pop_front();
            self.scrollback_info.pop_front();
        }
        self.lines_pushed = dropped_before + self.scrollback.len() as u64;
        (cursor_c.min(new_cols - 1), cursor_r - start, pending)
    }
}

/// A row counts as empty when every cell is a default-styled blank — a
/// blank with a background colour is still visible content.
fn row_is_empty(row: &[Cell]) -> bool {
    row.iter().all(|c| c.is_blank() && c.style == Style::default())
}

/// Step 2 of [`Grid::reflow`]: join soft-wrapped physical rows into logical
/// lines and split them again at `new_cols`. `cursor_offset` is the cursor's
/// column on physical row `cursor_phys` (plus one if a wrap was pending).
/// Returns the new rows and the cursor's new `(row, col)`.
#[allow(clippy::type_complexity)]
fn rewrap(
    physical: Vec<(Vec<Cell>, RowInfo)>,
    cursor_phys: usize,
    cursor_offset: usize,
    new_cols: usize,
) -> (Vec<(Vec<Cell>, RowInfo)>, (usize, usize, bool)) {
    let mut out: Vec<(Vec<Cell>, RowInfo)> = Vec::with_capacity(physical.len());
    let mut cursor = (0, 0, false);
    let mut line: Vec<Cell> = Vec::new();
    let mut line_cursor: Option<usize> = None;
    let count = physical.len();
    let mut marks = RowInfo::default();
    for (i, (mut row, info)) in physical.into_iter().enumerate() {
        let wrapped = info.wrapped;
        marks.prompt = marks.prompt.max(info.prompt);
        marks.output = marks.output.max(info.output);
        if i == cursor_phys {
            line_cursor = Some(line.len() + cursor_offset);
        }
        if !wrapped {
            while row.last().is_some_and(|c| c.is_blank() && c.style == Style::default()) {
                row.pop();
            }
        }
        line.extend(row);
        if !wrapped || i + 1 == count {
            let base = out.len();
            let (rows, pos) = split_line(std::mem::take(&mut line), new_cols, line_cursor.take());
            if let Some((r, c, pending)) = pos {
                cursor = (base + r, c, pending);
            }
            out.extend(rows);
            // The line's marks stay with its first row.
            let first = &mut out[base].1;
            first.prompt = marks.prompt;
            first.output = marks.output;
            marks = RowInfo::default();
        }
    }
    (out, cursor)
}

/// Split one logical line into rows of at most `cols` columns. Returns the
/// rows (every one but the last marked wrapped) and, if `cursor` (an offset
/// into the line's cells) was given, where it ends up: `(row, col,
/// wrap_pending)`. A cursor just past a row that is exactly full stays on
/// that row with a wrap pending, as it would after typing the text.
#[allow(clippy::type_complexity)]
fn split_line(cells: Vec<Cell>, cols: usize, cursor: Option<usize>) -> (Vec<(Vec<Cell>, RowInfo)>, Option<(usize, usize, bool)>) {
    let len = cells.len();
    let mut positions: Vec<(usize, usize)> = Vec::with_capacity(len);
    let mut rows: Vec<Vec<Cell>> = vec![Vec::with_capacity(cols)];
    let mut iter = cells.into_iter().peekable();
    while let Some(cell) = iter.next() {
        if cell.width == 0 {
            // A stray placeholder with no wide character before it.
            let r = rows.len() - 1;
            positions.push((r, rows[r].len().min(cols - 1)));
            continue;
        }
        let wide = cell.width == 2 && cols >= 2;
        let w = if wide { 2 } else { 1 };
        if rows.last().unwrap().len() + w > cols {
            rows.push(Vec::with_capacity(cols));
        }
        let r = rows.len() - 1;
        let c = rows[r].len();
        positions.push((r, c));
        if wide {
            let style = cell.style;
            rows[r].push(cell);
            rows[r].push(Cell::placeholder(style));
            if iter.peek().is_some_and(|n| n.width == 0) {
                iter.next();
                positions.push((r, c + 1));
            }
        } else if cell.width == 2 {
            // One-column window: a wide char can't fit at all.
            rows[r].push(Cell::blank_with_style(cell.style));
        } else {
            rows[r].push(cell);
        }
    }
    let cursor_pos = cursor.map(|off| {
        if off < positions.len() {
            let (r, c) = positions[off];
            (r, c, false)
        } else {
            let last = rows.len() - 1;
            let col = rows[last].len() + (off - positions.len());
            if col == cols {
                (last, cols - 1, true)
            } else {
                (last + col / cols, col % cols, false)
            }
        }
    });
    if let Some((r, _, _)) = cursor_pos {
        while rows.len() <= r {
            rows.push(Vec::new());
        }
    }
    let n = rows.len();
    let out = rows.into_iter().enumerate().map(|(i, r)| (r, RowInfo { wrapped: i + 1 < n, ..Default::default() })).collect();
    (out, cursor_pos)
}
