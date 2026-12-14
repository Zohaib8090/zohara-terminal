//! Converts `ut-grid` state into `ratatui` widgets. Kept separate from
//! `ut-renderer` (which stays toolkit-agnostic, producing ANSI text) since
//! this module's whole job is being ratatui-specific.

use ratatui::style::{Color as RColor, Modifier, Style as RStyle};
use ratatui::text::{Line, Span, Text};
use ut_grid::{Cell, Color, Grid, Style, Terminal};

/// Convert a `ut-grid` [`Grid`] into a ratatui [`Text`] — one [`Line`] per
/// row, each made of the minimal [`Span`] runs needed to reproduce every
/// style change left to right (mirrors `ut_renderer::render_row_ansi`'s
/// coalescing, just targeting ratatui spans instead of ANSI bytes).
pub fn grid_to_text(grid: &Grid) -> Text<'static> {
    let lines: Vec<Line<'static>> = (0..grid.rows).map(|r| cells_to_line(grid.row(r), grid.cols, |_| false)).collect();
    Text::from(lines)
}

/// What a pane actually shows: the terminal's *view* (the live screen, or
/// history if the user scrolled back) with the selection highlighted.
pub fn terminal_to_text(terminal: &Terminal) -> Text<'static> {
    let cols = terminal.cols();
    let has_selection = terminal.selection().is_some();
    let lines: Vec<Line<'static>> = (0..terminal.rows())
        .map(|r| cells_to_line(terminal.view_row(r), cols, |c| has_selection && terminal.is_selected(r, c)))
        .collect();
    Text::from(lines)
}

/// One row as the fewest spans that reproduce every style change. Rows
/// are padded to `cols` with blanks so ratatui repaints stale content.
fn cells_to_line(cells: &[Cell], cols: usize, selected: impl Fn(usize) -> bool) -> Line<'static> {
    let mut spans = Vec::new();
    let mut current: Option<(Style, bool)> = None;
    let mut current_text = String::new();
    let blank = Cell::blank();

    for col in 0..cols {
        let cell = cells.get(col).unwrap_or(&blank);
        if cell.width == 0 {
            continue; // wide-char placeholder
        }
        let key = (cell.style, selected(col));
        if current != Some(key) {
            if let Some((style, sel)) = current.take() {
                spans.push(Span::styled(std::mem::take(&mut current_text), cell_style(&style, sel)));
            }
            current = Some(key);
        }
        current_text.push_str(&cell.text);
    }
    if let Some((style, sel)) = current {
        spans.push(Span::styled(current_text, cell_style(&style, sel)));
    }
    Line::from(spans)
}

/// Selected cells are drawn in reverse video (flipping a cell that is
/// already reversed back, so the selection always stands out).
fn cell_style(style: &Style, selected: bool) -> RStyle {
    let s = to_ratatui_style(style);
    if selected {
        if style.reverse {
            s.remove_modifier(Modifier::REVERSED)
        } else {
            s.add_modifier(Modifier::REVERSED)
        }
    } else {
        s
    }
}

fn to_ratatui_style(style: &Style) -> RStyle {
    let mut s = RStyle::default();
    if !matches!(style.fg, Color::Default) {
        s = s.fg(to_ratatui_color(style.fg));
    }
    if !matches!(style.bg, Color::Default) {
        s = s.bg(to_ratatui_color(style.bg));
    }
    let mut modifiers = Modifier::empty();
    if style.bold {
        modifiers |= Modifier::BOLD;
    }
    if style.faint {
        modifiers |= Modifier::DIM;
    }
    if style.italic {
        modifiers |= Modifier::ITALIC;
    }
    if style.underline || style.double_underline {
        modifiers |= Modifier::UNDERLINED;
    }
    if style.blink {
        modifiers |= Modifier::SLOW_BLINK;
    }
    if style.reverse {
        modifiers |= Modifier::REVERSED;
    }
    if style.hidden {
        modifiers |= Modifier::HIDDEN;
    }
    if style.strikethrough {
        modifiers |= Modifier::CROSSED_OUT;
    }
    s.add_modifier(modifiers)
}

fn to_ratatui_color(color: Color) -> RColor {
    match color {
        Color::Default => RColor::Reset,
        Color::Indexed(i) => match i {
            0 => RColor::Black,
            1 => RColor::Red,
            2 => RColor::Green,
            3 => RColor::Yellow,
            4 => RColor::Blue,
            5 => RColor::Magenta,
            6 => RColor::Cyan,
            7 => RColor::Gray,
            8 => RColor::DarkGray,
            9 => RColor::LightRed,
            10 => RColor::LightGreen,
            11 => RColor::LightYellow,
            12 => RColor::LightBlue,
            13 => RColor::LightMagenta,
            14 => RColor::LightCyan,
            15 => RColor::White,
            other => RColor::Indexed(other),
        },
        Color::Rgb(r, g, b) => RColor::Rgb(r, g, b),
    }
}

/// Border color for a pane: highlighted when it's the focused one — a
/// small piece of "Pane activity indicators" / focus styling.
pub fn pane_border_style(focused: bool) -> RStyle {
    if focused {
        RStyle::default().fg(RColor::Cyan).add_modifier(Modifier::BOLD)
    } else {
        RStyle::default().fg(RColor::DarkGray)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ut_grid::Terminal;

    #[test]
    fn plain_text_produces_single_span_per_line() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"hello");
        let text = grid_to_text(t.grid());
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].spans.len(), 1);
        // Full row width is preserved (not trimmed) so ratatui repaints
        // stale content instead of leaving it behind.
        assert_eq!(text.lines[0].spans[0].content, "hello     ");
    }

    #[test]
    fn colored_text_gets_styled_span() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[31mred\x1b[0m");
        let text = grid_to_text(t.grid());
        let red_span = text.lines[0].spans.iter().find(|s| s.content.contains("red")).unwrap();
        assert_eq!(red_span.style.fg, Some(RColor::Red));
    }

    #[test]
    fn style_change_mid_row_splits_into_multiple_spans() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[1mB\x1b[22mN");
        let text = grid_to_text(t.grid());
        assert!(text.lines[0].spans.len() >= 2);
    }

    #[test]
    fn true_color_maps_to_rgb() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[38;2;10;20;30mX");
        let text = grid_to_text(t.grid());
        let span = &text.lines[0].spans[0];
        assert_eq!(span.style.fg, Some(RColor::Rgb(10, 20, 30)));
    }

    #[test]
    fn bold_sets_bold_modifier() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[1mbold");
        let text = grid_to_text(t.grid());
        assert!(text.lines[0].spans[0].style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn wide_char_placeholder_not_double_rendered() {
        let mut t = Terminal::new(10, 1);
        t.feed("中".as_bytes());
        let text = grid_to_text(t.grid());
        let joined: String = text.lines[0].spans.iter().map(|s| s.content.to_string()).collect();
        assert_eq!(joined.matches('中').count(), 1);
    }

    #[test]
    fn focused_border_differs_from_unfocused() {
        assert_ne!(pane_border_style(true), pane_border_style(false));
    }

    fn dummy_grid() -> Grid {
        Grid::new(5, 1)
    }

    #[test]
    fn empty_grid_produces_blank_line() {
        let g = dummy_grid();
        let text = grid_to_text(&g);
        assert_eq!(text.lines.len(), 1);
    }

    #[test]
    fn scrolled_view_and_selection_are_drawn() {
        let mut t = Terminal::new(6, 2);
        t.feed(b"one\r\ntwo\r\nthree");
        t.scroll_view(1);
        let text = terminal_to_text(&t);
        let row0: String = text.lines[0].spans.iter().map(|s| s.content.to_string()).collect();
        assert_eq!(row0.trim_end(), "one");
        t.start_selection(0, 0, ut_grid::SelectionKind::Line);
        let text = terminal_to_text(&t);
        assert!(text.lines[0].spans[0].style.add_modifier.contains(Modifier::REVERSED));
        assert!(!text.lines[1].spans[0].style.add_modifier.contains(Modifier::REVERSED));
    }
}
