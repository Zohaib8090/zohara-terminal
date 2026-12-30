//! Pictures on the screen.
//!
//! A picture is laid over cells, and each of those cells remembers which
//! [`Piece`] of it to show. So pictures scroll, go into the scrollback and
//! are erased or written over exactly like text, with no rules of their
//! own. How big a cell is in pixels comes from the front end; one that
//! can't draw pictures never says, and programs are then told there are
//! none.

use crate::{base64, Cell, Terminal};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use ut_pictures::kitty::Command;
use ut_pictures::{sixel, Picture, MOST_PIXELS};

/// Memory for pictures in one terminal; the oldest go first.
const MOST_BYTES: usize = 128 * 1024 * 1024;

/// The part of a placed picture one cell shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub placed: u32,
    pub column: u16,
    pub row: u16,
}

/// A picture laid over `columns` by `rows` cells.
#[derive(Debug, Clone)]
pub struct Placed {
    pub picture: Arc<Picture>,
    /// Different for every picture the program sent, for caching.
    pub key: u64,
    /// The part shown: left, top, width and height in pixels.
    pub source: (u32, u32, u32, u32),
    pub columns: u16,
    pub rows: u16,
    /// How much of those cells it covers, 0 to 1 each way: a picture shown
    /// at its own size rarely ends exactly at a cell's edge.
    pub covers: (f32, f32),
    /// The program's own numbers for it, 0 for none.
    id: u32,
    placement: u32,
}

#[derive(Default)]
pub(crate) struct Pictures {
    pub(crate) cell: Option<(u16, u16)>,
    placed: BTreeMap<u32, Placed>,
    last: u32,
    /// Pictures sent under a number, to be shown later or again.
    sent: VecDeque<(u32, u64, Arc<Picture>)>,
    given: u32,
    loading: Option<(Command, Vec<u8>)>,
    sixel: Option<sixel::Decoder>,
}

fn new_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Pictures {
    fn make_room(&mut self) {
        // One picture can be placed many times; its memory counts once.
        let mut seen = std::collections::HashSet::new();
        let placed = self.placed.values().map(|p| (p.key, p.picture.bytes()));
        let mut bytes: usize = placed.chain(self.sent.iter().map(|s| (s.1, s.2.bytes()))).filter(|(k, _)| seen.insert(*k)).map(|(_, b)| b).sum();
        while bytes > MOST_BYTES || self.placed.len() > 20_000 {
            let Some((_, old)) = self.placed.pop_first() else { break };
            self.sent.retain(|s| s.1 != old.key);
            if !self.placed.values().any(|p| p.key == old.key) {
                bytes -= old.picture.bytes();
            }
        }
        while bytes > MOST_BYTES || self.sent.len() > 2_000 {
            let Some((_, _, old)) = self.sent.pop_front() else { break };
            bytes = bytes.saturating_sub(old.bytes());
        }
    }
}

impl Terminal {
    /// The front end can draw pictures and its cells are this big.
    pub fn set_cell_pixels(&mut self, size: (u16, u16)) {
        self.pictures.cell = (size.0 > 0 && size.1 > 0).then_some(size);
    }

    pub fn cell_pixels(&self) -> Option<(u16, u16)> {
        self.pictures.cell
    }

    /// The picture a cell's [`Piece`] belongs to, while it's still kept.
    pub fn placed(&self, piece: Piece) -> Option<&Placed> {
        self.pictures.placed.get(&piece.placed)
    }

    pub(crate) fn sixel_begin(&mut self, background: u16) {
        self.pictures.sixel = self.pictures.cell.map(|_| sixel::Decoder::new(background));
    }

    pub(crate) fn sixel_put(&mut self, byte: u8) {
        if let Some(decoder) = &mut self.pictures.sixel {
            decoder.put(byte);
        }
    }

    pub(crate) fn sixel_end(&mut self) {
        let Some(picture) = self.pictures.sixel.take().and_then(sixel::Decoder::finish) else { return };
        let (column, source) = (self.cursor_col, (0, 0, picture.width, picture.height));
        self.place(Arc::new(picture), new_key(), &Command { source, ..Default::default() });
        // On to the line below, where text after a picture belongs.
        self.newline();
        self.cursor_col = column;
    }

    /// Lay a picture over the cells from the cursor on, scrolling as text
    /// would. The cursor ends on the last row, just right of the picture.
    fn place(&mut self, picture: Arc<Picture>, key: u64, how: &Command) {
        let Some((cell_w, cell_h)) = self.pictures.cell else { return };
        let (x, y) = (how.source.0.min(picture.width - 1), how.source.1.min(picture.height - 1));
        let part = |asked: u32, all: u32, from: u32| if asked == 0 { all - from } else { asked.min(all - from) };
        let source = (x, y, part(how.source.2, picture.width, x), part(how.source.3, picture.height, y));
        let (w, h) = (source.2 as f32 / f32::from(cell_w), source.3 as f32 / f32::from(cell_h));
        // Given only one side in cells, the other keeps the shape.
        let (w, h) = match (how.columns, how.rows) {
            (0, 0) => (w, h),
            (c, 0) => (c as f32, h * c as f32 / w),
            (0, r) => (w * r as f32 / h, r as f32),
            (c, r) => (c as f32, r as f32),
        };
        let cells = |v: f32| (v - 0.001).ceil().clamp(1.0, 2_000.0) as u16;
        let (columns, rows) = (cells(w), cells(h));
        let covers = ((w / f32::from(columns)).min(1.0), (h / f32::from(rows)).min(1.0));
        self.pictures.last = self.pictures.last.wrapping_add(1).max(1);
        let placed = self.pictures.last;
        self.pictures.placed.insert(placed, Placed { picture, key, source, columns, rows, covers, id: how.id, placement: how.placement });
        self.pictures.make_room();

        let (start_col, start_row) = (self.cursor_col, self.cursor_row);
        let style = crate::Style::default();
        for row in 0..rows {
            if row > 0 {
                if how.keep_cursor && self.cursor_row + 1 >= self.rows() {
                    break; // shown without moving anything
                }
                self.newline();
            }
            let at = self.cursor_row;
            for column in 0..columns {
                let col = start_col + usize::from(column);
                if col >= self.cols() {
                    break;
                }
                let cell = Cell { picture: Some(Piece { placed, column, row }), ..Cell::blank_with_style(style) };
                self.grid_mut().set(col, at, cell);
            }
        }
        if how.keep_cursor {
            (self.cursor_col, self.cursor_row) = (start_col, start_row);
        } else {
            self.cursor_col = (start_col + usize::from(columns)).min(self.cols() - 1);
        }
    }

    /// An application command (`ESC _`): only kitty's graphics are known.
    pub(crate) fn application_command(&mut self, data: &[u8]) {
        if self.pictures.cell.is_none() {
            return;
        }
        let Some(mut command) = Command::parse(data) else { return };
        let piece = std::mem::take(&mut command.payload);
        // Later pieces only say that there are more, so the first one counts.
        let (mut command, mut data) = match self.pictures.loading.take() {
            Some((first, data)) if command.action != 'd' => (Command { more: command.more, ..first }, data),
            _ => (command, Vec::new()),
        };
        match std::str::from_utf8(&piece).ok().and_then(base64::decode) {
            Some(more) if data.len() + more.len() <= MOST_PIXELS * 4 + 4096 => data.extend(more),
            _ => return self.answer_picture(&command, "EINVAL:broken or too much data"),
        }
        if command.more {
            self.pictures.loading = Some((command, data));
            return;
        }
        match command.action {
            't' | 'T' | 'q' => {
                let picture = match command.picture(data) {
                    Ok(p) => Arc::new(p),
                    Err(why) => return self.answer_picture(&command, why),
                };
                if command.action == 'q' {
                    return self.answer_picture(&command, "OK");
                }
                if command.id == 0 && command.number != 0 {
                    self.pictures.given = self.pictures.given.wrapping_add(1);
                    command.id = 0x4000_0000 | (self.pictures.given & 0x3fff_ffff);
                }
                let key = new_key();
                if command.id != 0 {
                    self.pictures.sent.retain(|s| s.0 != command.id);
                    self.pictures.sent.push_back((command.id, key, picture.clone()));
                    self.pictures.make_room();
                }
                if command.action == 'T' && !command.placeholders {
                    self.place(picture, key, &command);
                }
                self.answer_picture(&command, "OK");
            }
            'p' => {
                let Some((_, key, picture)) = self.pictures.sent.iter().find(|s| s.0 == command.id).cloned() else {
                    return self.answer_picture(&command, "ENOENT:no such picture");
                };
                if command.placement != 0 {
                    // The same placement again moves it.
                    self.pictures.placed.retain(|_, p| (p.id, p.placement) != (command.id, command.placement));
                }
                self.place(picture, key, &command);
                self.answer_picture(&command, "OK");
            }
            'd' => {
                let (id, placement) = (command.id, command.placement);
                match command.delete.to_ascii_lowercase() {
                    'a' => self.pictures.placed.clear(),
                    'i' => self.pictures.placed.retain(|_, p| p.id != id || (placement != 0 && p.placement != placement)),
                    _ => {}
                }
                match command.delete {
                    'A' => self.pictures.sent.clear(),
                    'I' => self.pictures.sent.retain(|s| s.0 != id),
                    _ => {}
                }
            }
            _ => self.answer_picture(&command, "ENOTSUP:not supported"),
        }
    }

    fn answer_picture(&mut self, command: &Command, text: &str) {
        let silent = if text == "OK" { command.quiet >= 1 } else { command.quiet >= 2 };
        if silent || (command.id == 0 && command.number == 0) {
            return;
        }
        let mut names = format!("i={}", command.id);
        if command.number != 0 {
            names.push_str(&format!(",I={}", command.number));
        }
        if command.placement != 0 {
            names.push_str(&format!(",p={}", command.placement));
        }
        self.reply(&format!("\x1b_G{names};{text}\x1b\\"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> Terminal {
        let mut t = Terminal::new(10, 5);
        t.set_cell_pixels((10, 20));
        t
    }

    fn piece(t: &Terminal, col: usize, row: usize) -> Option<(u16, u16)> {
        t.view_row(row)[col].picture.filter(|p| t.placed(*p).is_some()).map(|p| (p.column, p.row))
    }

    #[test]
    fn a_sixel_picture_covers_cells_and_scrolls_with_the_text() {
        let mut t = terminal();
        // 15 by 24 pixels: two columns, two rows.
        t.feed(b"ab\x1bPq#1;2;100;0;0!15~-!15~-!15~-!15~\x1b\\c");
        assert_eq!((piece(&t, 2, 0), piece(&t, 3, 1), piece(&t, 4, 0)), (Some((0, 0)), Some((1, 1)), None));
        let placed = t.placed(t.view_row(0)[2].picture.unwrap()).unwrap();
        assert_eq!((placed.columns, placed.rows), (2, 2));
        assert!((placed.covers.0 - 0.75).abs() < 0.01 && (placed.covers.1 - 0.6).abs() < 0.01);
        assert_eq!(t.view_row(2)[2].text, "c");
        t.feed(b"\r\n\n\n\n");
        assert_eq!(piece(&t, 3, 0), None);
        t.scroll_view(2);
        assert_eq!(piece(&t, 3, 1), Some((1, 1)));
        // Text written over it takes the cell; a narrower window cuts it.
        t.scroll_view(-9);
        t.feed(b"\x1b[H\x1bPq!30~\x1b\\\x1b[1;2HX");
        assert_eq!((piece(&t, 0, 0), piece(&t, 1, 0)), (Some((0, 0)), None));
        t.resize(1, 5);
        assert!(t.plain_text().iter().filter(|l| l.contains('X')).count() <= 1);
    }

    #[test]
    fn kitty_pictures_in_pieces_are_answered_shown_and_deleted() {
        let mut t = terminal();
        let data = base64::encode(&[200u8; 10 * 20 * 4]);
        let (a, b) = data.split_at(400);
        t.feed(format!("\x1b_Gi=31,s=1,v=1,a=q,f=24;AAAA\x1b\\\x1b_Ga=T,i=7,s=10,v=20,c=3,m=1;{a}\x1b\\").as_bytes());
        assert_eq!(t.take_replies(), b"\x1b_Gi=31;OK\x1b\\");
        assert_eq!(piece(&t, 0, 0), None);
        t.feed(format!("\x1b_Gm=0;{b}\x1b\\").as_bytes());
        assert_eq!(t.take_replies(), b"\x1b_Gi=7;OK\x1b\\");
        // Three columns wide keeps the shape, so three rows.
        assert_eq!((piece(&t, 2, 2), piece(&t, 3, 0)), (Some((2, 2)), None));
        assert_eq!((t.cursor_col, t.cursor_row), (3, 2));
        t.feed(b"\x1b_Ga=d,d=i,i=7\x1b\\");
        assert_eq!(piece(&t, 0, 0), None);
        t.feed(b"\x1b[H\x1b_Ga=p,i=7,C=1\x1b\\\x1b_Ga=p,i=8\x1b\\");
        assert_eq!((piece(&t, 0, 0), t.cursor_col), (Some((0, 0)), 0));
        assert_eq!(t.take_replies(), b"\x1b_Gi=7;OK\x1b\\\x1b_Gi=8;ENOENT:no such picture\x1b\\");
        t.feed(b"\x1b_Ga=T,t=f,i=9;L2V0Yy9wYXNzd2Q=\x1b\\");
        assert!(String::from_utf8(t.take_replies()).unwrap().contains("EINVAL"));
    }

    #[test]
    fn a_front_end_without_pictures_says_so() {
        let mut t = Terminal::new(10, 5);
        t.feed(b"\x1bPq~~\x1b\\\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\\x1b[c\x1b[16tx");
        assert_eq!(t.take_replies(), b"\x1b[?62;22c");
        assert_eq!(t.plain_text()[0], "x");
        let mut t = terminal();
        t.feed(b"\x1b[c\x1b[16t\x1b[14t\x1b[18t\x1b[?2;1;0S");
        assert_eq!(t.take_replies(), b"\x1b[?62;4;22c\x1b[6;20;10t\x1b[4;100;100t\x1b[8;5;10t\x1b[?2;0;4096;4096S");
    }

    #[test]
    fn memory_has_a_limit() {
        let mut t = Terminal::new(10, 5);
        t.set_cell_pixels((400, 400));
        // 2000 by 2000 pixels, 16 MB each.
        for _ in 0..12 {
            t.feed(b"\x1bPq\"1;1;2000;2000~\x1b\\");
        }
        let bytes: usize = t.pictures.placed.values().map(|p| p.picture.bytes()).sum();
        assert!(bytes <= MOST_BYTES && t.pictures.placed.len() >= 7);
    }
}
