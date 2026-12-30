//! Draws a terminal's cells onto the window.
//!
//! Every piece of text is placed at the column its cells are in, instead of
//! laying out whole lines: a symbol that comes from another font and isn't
//! exactly one cell wide then can't push the rest of its line sideways.
//! Lines, corners and blocks are drawn as shapes, so boxes in full-screen
//! programs close whatever the font or line spacing.

use crate::look::c32;
use egui::{pos2, vec2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2};
use ut_grid::{Cell, Color, CursorShape, Style, Terminal};
use ut_theme::Theme;
use ut_tui::find::Find;

/// How a pane is drawn this frame.
pub struct Look<'a> {
    pub theme: &'a Theme,
    pub font: FontId,
    pub cell: Vec2,
    pub focused: bool,
    /// Whether a blinking cursor is in its visible half.
    pub blink_on: bool,
    pub reorder: bool,
    pub find: Option<&'a Find>,
    /// A link under the pointer: view row, first and one past last column.
    pub link: Option<(usize, usize, usize)>,
}

/// Colours and lines for a run of text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub color: Color32,
    pub background: Option<Color32>,
    pub underline: bool,
    pub strike: bool,
    pub italic: bool,
}

/// Cells next to each other that are drawn the same way.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub column: usize,
    pub columns: usize,
    pub text: String,
    pub ink: Ink,
    /// Letters every fixed-width font has; anything else is placed alone.
    pub plain: bool,
}

pub fn ink(style: &Style, theme: &Theme) -> Ink {
    let mut fg = style.fg;
    // Bold text in one of the eight base colours uses its bright version,
    // as terminals have always done (there is no separate bold font here).
    if let (true, Color::Indexed(i @ 0..=7)) = (style.bold, fg) {
        fg = Color::Indexed(i + 8);
    }
    let mut color = color32(fg, theme).unwrap_or(c32(theme.foreground));
    if style.bold && matches!(fg, Color::Default) {
        let towards = if theme.background.is_dark() { ut_theme::Rgb(255, 255, 255) } else { ut_theme::Rgb(0, 0, 0) };
        color = c32(theme.foreground.mix(towards, 0.7));
    }
    let mut background = color32(style.bg, theme);
    if style.reverse {
        let behind = background.unwrap_or(c32(theme.background));
        background = Some(color);
        color = behind;
    }
    if style.faint {
        color = color.gamma_multiply(0.6);
    }
    if style.hidden {
        color = Color32::TRANSPARENT;
    }
    Ink { color, background, underline: style.underline || style.double_underline, strike: style.strikethrough, italic: style.italic }
}

fn color32(color: Color, theme: &Theme) -> Option<Color32> {
    match color {
        Color::Default => None,
        Color::Indexed(i) => Some(indexed(i, theme)),
        Color::Rgb(r, g, b) => Some(Color32::from_rgb(r, g, b)),
    }
}

/// The 256-colour palette: the theme's sixteen, then the fixed colour cube
/// and grey ramp every terminal shares.
pub fn indexed(i: u8, theme: &Theme) -> Color32 {
    match i {
        0..=15 => c32(theme.ansi[i as usize]),
        16..=231 => {
            let i = i - 16;
            let scale = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(scale(i / 36), scale((i % 36) / 6), scale(i % 6))
        }
        _ => Color32::from_gray(8 + (i - 232) * 10),
    }
}

/// What to mark a cell with on top of its own colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    #[default]
    None,
    Selected,
    Found,
    FoundCurrent,
}

/// Cut one row into runs. `mark` tells how each stored column is marked;
/// `reorder` joins and orders right-to-left text.
pub fn row_runs(cells: &[Cell], cols: usize, theme: &Theme, reorder: bool, mark: impl Fn(usize) -> Mark) -> Vec<Run> {
    let texts: Vec<&str> = cells.iter().take(cols).map(|c| if c.width == 0 { "" } else { c.text.as_str() }).collect();
    let laid_out = (reorder && texts.iter().any(|t| ut_bidi::has_rtl(t))).then(|| ut_bidi::layout(&texts));
    let mut out: Vec<Run> = Vec::new();
    for col in 0..texts.len() {
        let (text, from) = match &laid_out {
            Some((shown, order)) => (shown[col].as_str(), order[col]),
            None => (texts[col], col),
        };
        if text.is_empty() {
            continue; // the second half of a wide character
        }
        let mut ink = ink(&cells[from].style, theme);
        match mark(from) {
            Mark::None => {}
            Mark::Selected => (ink.background, ink.color) = (Some(c32(theme.selection)), c32(theme.foreground)),
            Mark::Found => ink.background = Some(c32(theme.background.mix(theme.warning(), 0.35))),
            Mark::FoundCurrent => (ink.background, ink.color) = (Some(c32(theme.warning())), c32(if theme.warning().is_dark() { ut_theme::Rgb(255, 255, 255) } else { ut_theme::Rgb(20, 20, 20) })),
        }
        let columns = cells[from].width.max(1) as usize;
        let plain = columns == 1 && text.len() == 1 && (' '..='~').contains(&text.chars().next().unwrap_or('\0'));
        match out.last_mut() {
            Some(last) if plain && last.plain && last.ink == ink && last.column + last.columns == col => {
                last.text.push_str(text);
                last.columns += 1;
            }
            _ => out.push(Run { column: col, columns, text: text.to_string(), ink, plain }),
        }
    }
    out
}

/// Pictures on their way to the screen, by `Placed::key`, with the time each
/// was last seen.
pub type Textures = std::collections::HashMap<u64, (egui::TextureHandle, f64)>;

/// Draw the pictures in the view, over the cells that belong to them.
pub fn pictures(painter: &Painter, origin: Pos2, terminal: &Terminal, cell: Vec2, textures: &mut Textures) {
    let ctx = painter.ctx();
    let now = ctx.input(|i| i.time);
    for row in 0..terminal.rows() {
        let cells = terminal.view_row(row);
        let mut col = 0;
        while col < cells.len() {
            let Some(piece) = cells[col].picture else {
                col += 1;
                continue;
            };
            // Neighbours that show neighbouring parts are drawn as one.
            let mut end = col + 1;
            while end < cells.len() && cells[end].picture == Some(ut_grid::Piece { column: piece.column + (end - col) as u16, ..piece }) {
                end += 1;
            }
            let columns = (end - col) as f32;
            let start = col;
            col = end;
            let Some(placed) = terminal.placed(piece) else { continue };
            let (texture, seen) = textures.entry(placed.key).or_insert_with(|| (ctx.load_texture("picture", image(ctx, &placed.picture), egui::TextureOptions::LINEAR), now));
            *seen = now;
            // From 0 to 1 over all the cells the picture lies on.
            let (all_w, all_h) = (f32::from(placed.columns), f32::from(placed.rows));
            let (left, top) = (f32::from(piece.column) / all_w, f32::from(piece.row) / all_h);
            let right = (left + columns / all_w).min(placed.covers.0);
            let bottom = (top + 1.0 / all_h).min(placed.covers.1);
            if right <= left || bottom <= top {
                continue;
            }
            let at = origin + egui::vec2(start as f32 * cell.x, row as f32 * cell.y);
            let rect = Rect::from_min_size(at, egui::vec2((right - left) * all_w * cell.x, (bottom - top) * all_h * cell.y));
            let (x, y, w, h) = placed.source;
            let (full_w, full_h) = (placed.picture.width as f32, placed.picture.height as f32);
            let u = |part: f32| (x as f32 + part / placed.covers.0 * w as f32) / full_w;
            let v = |part: f32| (y as f32 + part / placed.covers.1 * h as f32) / full_h;
            painter.image(texture.id(), rect, Rect::from_min_max(pos2(u(left), v(top)), pos2(u(right), v(bottom))), Color32::WHITE);
        }
    }
}

/// The picture for the graphics card, thinned out if it's larger than that
/// can hold.
fn image(ctx: &egui::Context, p: &ut_pictures::Picture) -> egui::ColorImage {
    let most = ctx.input(|i| i.max_texture_side).max(1);
    let (w, h) = (p.width as usize, p.height as usize);
    let step = w.max(h).div_ceil(most).max(1);
    if step == 1 {
        return egui::ColorImage::from_rgba_unmultiplied([w, h], &p.pixels);
    }
    let size = [w.div_ceil(step), h.div_ceil(step)];
    let rows = (0..h).step_by(step).flat_map(|y| (0..w).step_by(step).map(move |x| (y * w + x) * 4));
    let pixels: Vec<u8> = rows.flat_map(|i| [p.pixels[i], p.pixels[i + 1], p.pixels[i + 2], p.pixels[i + 3]]).collect();
    egui::ColorImage::from_rgba_unmultiplied(size, &pixels)
}

/// Draw the terminal's view with its top left corner at `origin`.
pub fn terminal(painter: &Painter, origin: Pos2, terminal: &Terminal, look: &Look) {
    let theme = look.theme;
    let ppp = painter.ctx().pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    let cell_rect = |row: usize, col: usize, columns: usize| {
        let y = origin.y + row as f32 * look.cell.y;
        Rect::from_min_max(
            pos2(snap(origin.x + col as f32 * look.cell.x), snap(y)),
            pos2(snap(origin.x + (col + columns) as f32 * look.cell.x), snap(y + look.cell.y)),
        )
    };
    let selecting = terminal.selection().is_some();
    for row in 0..terminal.rows() {
        let line = terminal.view_line_number(row);
        let mark = |col: usize| {
            if selecting && terminal.is_selected(row, col) {
                return Mark::Selected;
            }
            match look.find.and_then(|f| f.at(line, col)) {
                Some(true) => Mark::FoundCurrent,
                Some(false) => Mark::Found,
                None => Mark::None,
            }
        };
        let runs = row_runs(terminal.view_row(row), terminal.cols(), theme, look.reorder, mark);
        for run in &runs {
            if let Some(background) = run.ink.background {
                painter.rect_filled(cell_rect(row, run.column, run.columns), 0.0, background);
            }
        }
        for run in &runs {
            let rect = cell_rect(row, run.column, run.columns);
            if run.text.trim().is_empty() && !run.ink.underline && !run.ink.strike {
                continue;
            }
            draw_run(painter, rect, run, look);
        }
        if let Some((at, from, to)) = look.link {
            if at == row {
                let r = cell_rect(row, from, to - from);
                painter.hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0_f32, c32(theme.accent)));
            }
        }
    }
    cursor(painter, terminal, look, cell_rect);
}

fn draw_run(painter: &Painter, rect: Rect, run: &Run, look: &Look) {
    let color = run.ink.color;
    let first = run.text.chars().next().unwrap_or(' ');
    if !run.plain && line_symbol(painter, rect, first, color) {
        return;
    }
    let mut font = look.font.clone();
    let mut width = rect.width();
    if !run.plain {
        // A symbol from another font: fit it to its cells. Arabic letters
        // are also widened, or the joins between them would show gaps.
        let natural = painter.layout_no_wrap(run.text.clone(), font.clone(), color).size().x;
        let joins = ('\u{fb50}'..='\u{feff}').contains(&first);
        if natural > width + 0.5 || (joins && natural > 0.0) {
            font.size *= (width / natural).clamp(0.6, 1.35);
        }
        width = width.max(natural);
    }
    let format = egui::TextFormat { font_id: font, color, italics: run.ink.italic, ..Default::default() };
    let mut job = egui::text::LayoutJob::single_section(run.text.clone(), format);
    job.wrap.max_width = f32::INFINITY;
    let galley = painter.layout_job(job);
    let top = rect.top() + (rect.height() - galley.size().y) / 2.0;
    let left = if run.plain { rect.left() } else { rect.left() + (rect.width() - galley.size().x).max(0.0) / 2.0 };
    painter.galley(pos2(left, top), galley, color);
    let _ = width;
    if run.ink.underline {
        painter.hline(rect.x_range(), rect.bottom() - 1.5, Stroke::new(1.0_f32, color));
    }
    if run.ink.strike {
        painter.hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, color));
    }
}

/// Which arms a box-drawing character has, as line widths:
/// left, right, up, down. 1 is a thin line, 2 a thick one.
fn arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' | '╌' | '┄' | '┈' => [1, 1, 0, 0],
        '━' | '╍' | '┅' | '┉' => [2, 2, 0, 0],
        '│' | '╎' | '┆' | '┊' => [0, 0, 1, 1],
        '┃' | '╏' | '┇' | '┋' => [0, 0, 2, 2],
        '┌' => [0, 1, 0, 1],
        '┐' => [1, 0, 0, 1],
        '└' => [0, 1, 1, 0],
        '┘' => [1, 0, 1, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '┏' => [0, 2, 0, 2],
        '┓' => [2, 0, 0, 2],
        '┗' => [0, 2, 2, 0],
        '┛' => [2, 0, 2, 0],
        '┣' => [0, 2, 2, 2],
        '┫' => [2, 0, 2, 2],
        '┳' => [2, 2, 0, 2],
        '┻' => [2, 2, 2, 0],
        '╋' => [2, 2, 2, 2],
        '╴' => [1, 0, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 0, 1],
        _ => return None,
    })
}

/// Part of a cell covered by a block character: left, top, right, bottom
/// as fractions, and how solid it is.
fn block(c: char) -> Option<(f32, f32, f32, f32, f32)> {
    let n = c as u32;
    Some(match c {
        '█' => (0.0, 0.0, 1.0, 1.0, 1.0),
        '▀' => (0.0, 0.0, 1.0, 0.5, 1.0),
        '▐' => (0.5, 0.0, 1.0, 1.0, 1.0),
        '░' => (0.0, 0.0, 1.0, 1.0, 0.25),
        '▒' => (0.0, 0.0, 1.0, 1.0, 0.5),
        '▓' => (0.0, 0.0, 1.0, 1.0, 0.75),
        '▔' => (0.0, 0.0, 1.0, 0.125, 1.0),
        '▕' => (0.875, 0.0, 1.0, 1.0, 1.0),
        // ▁ to ▇ grow from the bottom, ▉ to ▏ shrink from the right.
        '▁'..='▇' => (0.0, 1.0 - (n - 0x2580) as f32 / 8.0, 1.0, 1.0, 1.0),
        '▉'..='▏' => (0.0, 0.0, (0x2590 - n) as f32 / 8.0, 1.0, 1.0),
        _ => return None,
    })
}

/// Draw line, block and prompt-arrow symbols as shapes. False if `c`
/// isn't one.
fn line_symbol(painter: &Painter, rect: Rect, c: char, color: Color32) -> bool {
    if let Some((l, t, r, b, solid)) = block(c) {
        let part = Rect::from_min_max(rect.lerp_inside(vec2(l, t)), rect.lerp_inside(vec2(r, b)));
        painter.rect_filled(part, 0.0, color.gamma_multiply(solid));
        return true;
    }
    let thin = (rect.height() / 14.0).max(1.0).round();
    let m = rect.center();
    if let Some([l, r, u, d]) = arms(c) {
        let bar = |from: Pos2, to: Pos2, w: u8| {
            if w > 0 {
                let half = Vec2::splat(thin * f32::from(w) / 2.0);
                let a = Rect::from_two_pos(from, to);
                let grown = if (from.y - to.y).abs() < 0.01 { Rect::from_min_max(a.min - vec2(0.0, half.y), a.max + vec2(0.0, half.y)) } else { Rect::from_min_max(a.min - vec2(half.x, 0.0), a.max + vec2(half.x, 0.0)) };
                painter.rect_filled(grown, 0.0, color);
            }
        };
        let reach = thin / 2.0;
        bar(pos2(rect.left(), m.y), pos2(m.x + reach, m.y), l);
        bar(pos2(m.x - reach, m.y), pos2(rect.right(), m.y), r);
        bar(pos2(m.x, rect.top()), pos2(m.x, m.y + reach), u);
        bar(pos2(m.x, m.y - reach), pos2(m.x, rect.bottom()), d);
        return true;
    }
    let stroke = Stroke::new(thin, color);
    // Rounded corners: from the edge's middle, around the cell's middle.
    let corner = match c {
        '╭' => Some((pos2(rect.right(), m.y), pos2(m.x, rect.bottom()))),
        '╮' => Some((pos2(rect.left(), m.y), pos2(m.x, rect.bottom()))),
        '╯' => Some((pos2(rect.left(), m.y), pos2(m.x, rect.top()))),
        '╰' => Some((pos2(rect.right(), m.y), pos2(m.x, rect.top()))),
        _ => None,
    };
    if let Some((a, b)) = corner {
        painter.add(egui::epaint::QuadraticBezierShape { points: [a, m, b], closed: false, fill: Color32::TRANSPARENT, stroke: stroke.into() });
        return true;
    }
    let arrow = match c {
        '\u{e0b0}' => vec![rect.left_top(), pos2(rect.right(), m.y), rect.left_bottom()],
        '\u{e0b2}' => vec![rect.right_top(), pos2(rect.left(), m.y), rect.right_bottom()],
        '\u{e0b1}' => {
            painter.add(egui::Shape::line(vec![rect.left_top(), pos2(rect.right(), m.y), rect.left_bottom()], stroke));
            return true;
        }
        '\u{e0b3}' => {
            painter.add(egui::Shape::line(vec![rect.right_top(), pos2(rect.left(), m.y), rect.right_bottom()], stroke));
            return true;
        }
        _ => return false,
    };
    painter.add(egui::Shape::convex_polygon(arrow, color, Stroke::NONE));
    true
}

/// The column a stored cell is drawn in.
fn shown_column(terminal: &Terminal, row: usize, col: usize, reorder: bool) -> usize {
    let cells = terminal.view_row(row);
    let texts: Vec<&str> = cells.iter().map(|c| if c.width == 0 { "" } else { c.text.as_str() }).collect();
    if !reorder || col >= texts.len() || !texts.iter().any(|t| ut_bidi::has_rtl(t)) {
        return col;
    }
    ut_bidi::visual_order(&texts).iter().position(|&from| from == col).unwrap_or(col)
}

fn cursor(painter: &Painter, terminal: &Terminal, look: &Look, cell_rect: impl Fn(usize, usize, usize) -> Rect) {
    let Some((col, row)) = terminal.view_cursor().filter(|_| terminal.cursor_visible) else { return };
    let color = c32(if look.focused { look.theme.cursor } else { look.theme.muted() });
    let cell = terminal.view_row(row).get(col);
    let rect = cell_rect(row, shown_column(terminal, row, col, look.reorder), cell.map_or(1, |c| c.width.max(1) as usize));
    if !look.focused {
        // An outline says "typing doesn't go here".
        painter.rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0_f32, color));
        return;
    }
    if terminal.cursor_blink && !look.blink_on {
        return;
    }
    match terminal.cursor_shape {
        CursorShape::Block => {
            painter.rect_filled(rect, 0.0, color);
            // The letter under the cursor, in the background's colour.
            if let Some(cell) = cell.filter(|c| !c.text.trim().is_empty()) {
                let ink = Ink { color: c32(look.theme.background), background: None, underline: false, strike: false, italic: cell.style.italic };
                let plain = cell.width == 1 && cell.text.is_ascii();
                draw_run(painter, rect, &Run { column: 0, columns: 1, text: cell.text.clone(), ink, plain }, look);
            }
        }
        CursorShape::Underline => {
            painter.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.max), 0.0, color);
        }
        CursorShape::Bar => {
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ut_theme::zohara_dark;

    fn runs(cols: usize, bytes: &str) -> Vec<Run> {
        let mut t = Terminal::new(cols, 1);
        t.feed(bytes.as_bytes());
        row_runs(t.view_row(0), cols, &zohara_dark(), true, |_| Mark::None)
    }

    #[test]
    fn plain_text_is_one_run() {
        let r = runs(10, "hello");
        assert_eq!((r.len(), r[0].text.as_str(), r[0].columns), (1, "hello     ", 10));
    }

    #[test]
    fn colours_come_from_the_theme() {
        let r = runs(10, "\x1b[31mred\x1b[0m");
        assert_eq!((r[0].text.as_str(), r[0].ink.color), ("red", c32(zohara_dark().ansi[1])));
        assert_eq!(runs(10, "\x1b[38;2;10;20;30mX")[0].ink.color, Color32::from_rgb(10, 20, 30));
        assert_eq!(runs(10, "\x1b[31;7mX")[0].ink.background, Some(c32(zohara_dark().ansi[1])));
        assert!(runs(10, "\x1b[1mB\x1b[22mN").len() >= 2);
    }

    #[test]
    fn a_wide_character_stands_alone_and_keeps_the_columns_after_it() {
        let r = runs(10, "a中b");
        assert_eq!(r.iter().map(|r| (r.column, r.columns, r.plain)).collect::<Vec<_>>(), [(0, 1, true), (1, 2, false), (3, 7, true)]);
    }

    #[test]
    fn urdu_is_drawn_from_the_right() {
        // The word's first letter ends up in its rightmost column.
        let r = runs(6, "$ سلا");
        let shown: Vec<usize> = r.iter().filter(|r| !r.plain).map(|r| r.column).collect();
        assert_eq!(shown, [2, 3, 4]);
        assert_eq!(r.iter().find(|r| r.column == 0).unwrap().text, "$ ");
        assert!(('\u{feb1}'..='\u{feb4}').contains(&r.iter().find(|r| r.column == 4).unwrap().text.chars().next().unwrap()), "seen is on the right, joined");
    }

    #[test]
    fn the_shared_palette_is_right() {
        let t = zohara_dark();
        assert_ne!(indexed(196, &t), indexed(21, &t));
        assert!(indexed(232, &t).r() < indexed(255, &t).r());
    }

    #[test]
    fn marks_change_the_colours() {
        let mut t = Terminal::new(6, 2);
        t.feed(b"one\r\ntwo");
        let theme = zohara_dark();
        let r = row_runs(t.view_row(0), 6, &theme, true, |c| if c < 3 { Mark::Selected } else { Mark::None });
        assert_eq!((r.len(), r[0].text.as_str(), r[0].ink.background), (2, "one", Some(c32(theme.selection))));
    }

    #[test]
    fn every_box_symbol_meets_its_neighbours() {
        // A corner's arms must match the lines it connects.
        assert_eq!(arms('┌'), Some([0, 1, 0, 1]));
        assert_eq!(arms('┼'), Some([1, 1, 1, 1]));
        assert_eq!(block('▄').map(|b| b.1), Some(0.5));
        assert_eq!(block('▌').map(|b| b.2), Some(0.5));
        assert_eq!(arms('x'), None);
    }
}
