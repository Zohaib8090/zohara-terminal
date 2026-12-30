//! Converts `ut-grid` state into `egui` text layout. The counterpart of
//! `ut-tui`'s `render.rs`, targeting `egui::text::LayoutJob` instead of
//! ratatui spans — both are plain data structures, buildable and
//! inspectable without a window, which is what keeps this testable.

use egui::{Color32, FontId, TextFormat};
use crate::look::c32;
use ut_grid::{Cell, Color, Grid, Style, Terminal};
use ut_theme::Theme;

/// Convert a `ut-grid` [`Grid`] into one [`egui::text::LayoutJob`] per row,
/// each made of the minimal styled runs needed to reproduce every style
/// change left to right.
pub fn grid_to_rows(grid: &Grid, font_size: f32, theme: &Theme) -> Vec<egui::text::LayoutJob> {
    (0..grid.rows).map(|r| row_to_layout_job(grid, r, font_size, theme)).collect()
}

/// Convert the whole grid into a single [`egui::text::LayoutJob`] with rows
/// joined by newlines — what a pane widget actually renders (one `egui::Label`
/// draws a whole pane in one pass instead of one per row).
pub fn grid_to_layout_job(grid: &Grid, font_size: f32, theme: &Theme) -> egui::text::LayoutJob {
    let mut combined = egui::text::LayoutJob::default();
    let font = FontId::monospace(font_size);
    for r in 0..grid.rows {
        let row_job = row_to_layout_job(grid, r, font_size, theme);
        for section in row_job.sections {
            let text = &row_job.text[section.byte_range.clone()];
            combined.append(text, 0.0, section.format);
        }
        if r + 1 < grid.rows {
            combined.append("\n", 0.0, TextFormat { font_id: font.clone(), ..Default::default() });
        }
    }
    combined
}

/// What a pane shows: the terminal's view (live screen or scrolled-back
/// history) with the selection highlighted, as one layout job with rows
/// joined by newlines. Every row is padded to the full width so rows line
/// up and the text's size maps exactly onto the cell grid.
pub fn terminal_to_layout_job(terminal: &Terminal, font_size: f32, theme: &Theme) -> egui::text::LayoutJob {
    let mut combined = egui::text::LayoutJob::default();
    let font = FontId::monospace(font_size);
    let rows = terminal.rows();
    let has_selection = terminal.selection().is_some();
    for r in 0..rows {
        let row_job = cells_to_layout_job(terminal.view_row(r), terminal.cols(), font_size, theme, |c| has_selection && terminal.is_selected(r, c));
        for section in row_job.sections {
            let text = &row_job.text[section.byte_range.clone()];
            combined.append(text, 0.0, section.format);
        }
        if r + 1 < rows {
            combined.append("\n", 0.0, TextFormat { font_id: font.clone(), ..Default::default() });
        }
    }
    combined
}

fn row_to_layout_job(grid: &Grid, row: usize, font_size: f32, theme: &Theme) -> egui::text::LayoutJob {
    cells_to_layout_job(grid.row(row), grid.cols, font_size, theme, |_| false)
}

fn cells_to_layout_job(cells: &[Cell], cols: usize, font_size: f32, theme: &Theme, selected: impl Fn(usize) -> bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut current: Option<(Style, bool)> = None;
    let mut current_text = String::new();
    let font = FontId::monospace(font_size);
    let blank = Cell::blank();

    let flush = |job: &mut egui::text::LayoutJob, text: &mut String, key: &(Style, bool), font: &FontId| {
        if text.is_empty() {
            return;
        }
        let mut fmt = to_text_format(&key.0, font.clone(), theme);
        if key.1 {
            fmt.background = c32(theme.selection);
            fmt.color = c32(theme.foreground);
        }
        job.append(text, 0.0, fmt);
        text.clear();
    };

    for col in 0..cols {
        let cell = cells.get(col).unwrap_or(&blank);
        if cell.width == 0 {
            continue; // wide-char placeholder
        }
        let key = (cell.style, selected(col));
        if current != Some(key) {
            if let Some(prev) = current {
                flush(&mut job, &mut current_text, &prev, &font);
            }
            current = Some(key);
        }
        current_text.push_str(&cell.text);
    }
    if let Some(prev) = current {
        flush(&mut job, &mut current_text, &prev, &font);
    }
    job
}

fn to_text_format(style: &Style, font: FontId, theme: &Theme) -> TextFormat {
    let mut fmt = TextFormat { font_id: font, ..Default::default() };
    let mut fg = style.fg;
    // Bold text in one of the eight base colours uses its bright version,
    // as terminals have always done (there is no separate bold font here).
    if let (true, Color::Indexed(i @ 0..=7)) = (style.bold, fg) {
        fg = Color::Indexed(i + 8);
    }
    fmt.color = color32(fg, theme, c32(theme.foreground));
    if style.bold && matches!(fg, Color::Default) {
        let towards = if theme.background.is_dark() { ut_theme::Rgb(255, 255, 255) } else { ut_theme::Rgb(0, 0, 0) };
        fmt.color = c32(theme.foreground.mix(towards, 0.7));
    }
    if !matches!(style.bg, Color::Default) {
        fmt.background = color32(style.bg, theme, Color32::TRANSPARENT);
    }
    if style.reverse {
        std::mem::swap(&mut fmt.color, &mut fmt.background);
        if fmt.color == Color32::TRANSPARENT {
            fmt.color = c32(theme.background);
        }
    }
    if style.underline || style.double_underline {
        fmt.underline = egui::Stroke::new(1.0_f32, fmt.color);
    }
    if style.strikethrough {
        fmt.strikethrough = egui::Stroke::new(1.0_f32, fmt.color);
    }
    fmt.italics = style.italic;
    if style.faint {
        fmt.color = fmt.color.gamma_multiply(0.6);
    }
    if style.hidden {
        fmt.color = Color32::TRANSPARENT;
    }
    fmt
}

fn color32(color: Color, theme: &Theme, default: Color32) -> Color32 {
    match color {
        Color::Default => default,
        Color::Indexed(i) => indexed(i, theme),
        Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// The 256-colour palette: the theme's sixteen, then the fixed colour cube
/// and grey ramp every terminal shares.
fn indexed(i: u8, theme: &Theme) -> Color32 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ut_grid::Terminal;
    use ut_theme::zohara_dark;

    #[test]
    fn plain_text_produces_single_section() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"hello");
        let rows = grid_to_rows(t.grid(), 14.0, &zohara_dark());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sections.len(), 1);
        assert_eq!(rows[0].text, "hello     ");
    }

    #[test]
    fn colored_text_maps_to_ansi_red() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[31mred\x1b[0m");
        let rows = grid_to_rows(t.grid(), 14.0, &zohara_dark());
        let red_section = rows[0].sections.iter().find(|s| rows[0].text[s.byte_range.clone()].contains("red")).unwrap();
        assert_eq!(red_section.format.color, c32(zohara_dark().ansi[1]));
    }

    #[test]
    fn style_change_splits_into_multiple_sections() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[1mB\x1b[22mN");
        let rows = grid_to_rows(t.grid(), 14.0, &zohara_dark());
        assert!(rows[0].sections.len() >= 2);
    }

    #[test]
    fn true_color_maps_directly() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[38;2;10;20;30mX");
        let rows = grid_to_rows(t.grid(), 14.0, &zohara_dark());
        assert_eq!(rows[0].sections[0].format.color, Color32::from_rgb(10, 20, 30));
    }

    #[test]
    fn reverse_video_swaps_fg_and_bg() {
        let mut t = Terminal::new(10, 1);
        t.feed(b"\x1b[31;7mX");
        let rows = grid_to_rows(t.grid(), 14.0, &zohara_dark());
        let fmt = &rows[0].sections[0].format;
        assert_eq!(fmt.background, c32(zohara_dark().ansi[1]));
    }

    #[test]
    fn wide_char_placeholder_not_double_rendered() {
        let mut t = Terminal::new(10, 1);
        t.feed("中".as_bytes());
        let rows = grid_to_rows(t.grid(), 14.0, &zohara_dark());
        assert_eq!(rows[0].text.matches('中').count(), 1);
    }

    #[test]
    fn indexed_256_color_cube_produces_distinct_colors() {
        assert_ne!(indexed(196, &zohara_dark()), indexed(21, &zohara_dark()));
    }

    #[test]
    fn grayscale_ramp_is_monotonic() {
        let low = indexed(232, &zohara_dark());
        let high = indexed(255, &zohara_dark());
        assert!(low.r() < high.r());
    }

    #[test]
    fn view_and_selection_are_rendered() {
        let mut t = Terminal::new(6, 2);
        t.feed(b"one\r\ntwo\r\nthree");
        t.scroll_view(1);
        let job = terminal_to_layout_job(&t, 14.0, &zohara_dark());
        assert!(job.text.starts_with("one   \ntwo"));
        t.start_selection(1, 0, ut_grid::SelectionKind::Line);
        let job = terminal_to_layout_job(&t, 14.0, &zohara_dark());
        assert!(job.sections.iter().any(|s| s.format.background == c32(zohara_dark().selection) && job.text[s.byte_range.clone()].starts_with("two")));
    }
}
