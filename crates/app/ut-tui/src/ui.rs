//! The actual frame-drawing function, separate from `render.rs` (which
//! only converts one `Grid` into ratatui spans) and from `main.rs` (which
//! owns the real terminal / event loop). Kept as a plain function taking
//! `&mut Frame` so it can be exercised against `ratatui::backend::TestBackend`
//! in tests, with no real terminal involved.

use crate::render::{pane_border_style, terminal_to_text};
use crate::panel::Panel;
use crate::{App, PromptState};
use ratatui::layout::Rect as RRect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use ut_ui::Rect as URect;

/// Where each visible pane goes inside `area`: `(pane id, outer rect
/// including its border, inner rect its text fills)`. The bottom row of
/// `area` is kept for the status line. Shared by [`draw`] and
/// [`fit_panes`], so the size a pane's shell is told always matches the
/// space it is drawn in.
pub fn pane_areas(app: &App, area: RRect) -> Vec<(u64, RRect, RRect)> {
    let panes_area = panes_area(area);
    let bounds = URect { x: 0.0, y: 0.0, w: panes_area.width as f32, h: panes_area.height as f32 };
    app.layout
        .effective_layout()
        .rects(bounds)
        .into_iter()
        .map(|(id, rect)| {
            let outer = to_ratatui_rect(rect, panes_area);
            let inner = Block::default().borders(Borders::ALL).inner(outer);
            (id, outer, inner)
        })
        .collect()
}

/// The part of the screen panes live in: everything but the status line.
pub fn panes_area(area: RRect) -> RRect {
    RRect { height: area.height.saturating_sub(1), ..area }
}

/// Tell every visible pane its real size (its shell gets SIGWINCH and the
/// text re-wraps). Call before each [`draw`] — cheap when nothing changed,
/// since a pane is only touched if its size differs.
pub fn fit_panes(app: &mut App, area: RRect) {
    for (id, _, inner) in pane_areas(app, area) {
        let (cols, rows) = (inner.width.max(1), inner.height.max(1));
        if let Some(pane) = app.tab.panes_mut().iter_mut().find(|p| p.id == id) {
            if pane.terminal.cols() != cols as usize || pane.terminal.rows() != rows as usize {
                let _ = pane.resize(cols, rows);
            }
        }
    }
}

/// `notice` is something to tell the user, in the bottom line.
pub fn draw(frame: &mut Frame, app: &App, notice: Option<&str>) {
    let area = frame.area();
    let active_id = app.tab.active_pane().map(|p| p.id);
    let prompting = app.prompt.is_prompting();

    for (pane_id, rrect, inner) in pane_areas(app, area) {
        let Some(terminal) = app.grid_for(pane_id) else { continue };
        let focused = Some(pane_id) == active_id;
        let mut title = format!(" {} ", pane_title(app, pane_id));
        if terminal.view_offset() > 0 {
            title.push_str(&format!("[↑ {} of {}] ", terminal.view_offset(), terminal.scrollback_len()));
        }
        let block = Block::default().borders(Borders::ALL).border_style(pane_border_style(focused)).title(title);
        frame.render_widget(block, rrect);
        frame.render_widget(Paragraph::new(terminal_to_text(terminal)), inner);
        if focused && !prompting && terminal.cursor_visible {
            if let Some((col, row)) = terminal.view_cursor() {
                if (col as u16) < inner.width && (row as u16) < inner.height {
                    frame.set_cursor_position((inner.x + col as u16, inner.y + row as u16));
                }
            }
        }
    }

    draw_status_line(frame, app, area, notice);
    if let Some(panel) = &app.panel {
        draw_panel(frame, app, panel, panes_area(area));
    }

    // Confirmation prompts are drawn *over* the bottom of the panes rather
    // than taking space from them, so asking a question never resizes (and
    // re-wraps) the shells underneath.
    let prompt_lines: Option<Vec<Line>> = match &app.prompt {
        PromptState::Confirming { pending_line, report_summary, phrase, typed } => {
            let mut lines = vec![Line::styled(if phrase.is_some() { "Run this command?" } else { "Run this command? (y/n)" }, warn_style()), Line::raw(format!("  {pending_line}"))];
            lines.extend(report_summary.iter().map(|s| Line::raw(s.clone())));
            if let Some(phrase) = phrase {
                lines.push(Line::raw(format!("Type {phrase} and press Enter to run it, Esc to leave it: {typed}_")));
            }
            Some(lines)
        }
        PromptState::ConfirmingUnknown => Some(vec![
            Line::styled("Line edited in the shell (history/completion/search) — contents unknown.", warn_style()),
            Line::raw("y = send Enter anyway, n = erase the line (Ctrl+U) and start over"),
        ]),
        PromptState::ConfirmingPaste { report_summary, .. } => {
            let mut lines = vec![Line::styled("Paste this into the shell? (y/n)", warn_style())];
            lines.extend(report_summary.iter().map(|s| Line::raw(s.clone())));
            Some(lines)
        }
        PromptState::Normal => None,
    };
    if let Some(lines) = prompt_lines {
        let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(1)).max(3);
        let prompt_area = RRect { x: 0, y: panes_area(area).bottom().saturating_sub(height), width: area.width, height };
        let block = Block::default().borders(Borders::ALL).title(" confirm ");
        frame.render_widget(Clear, prompt_area);
        frame.render_widget(Paragraph::new(Text::from(lines)).block(block), prompt_area);
    }
}

fn warn_style() -> Style {
    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
}

/// A pane's label: the window title its program set, if any.
fn pane_title(app: &App, pane_id: u64) -> String {
    match app.grid_for(pane_id) {
        Some(t) if !t.title.is_empty() => t.title.clone(),
        _ => format!("pane {pane_id}"),
    }
}

fn draw_panel(frame: &mut Frame, app: &App, panel: &Panel, area: RRect) {
    let chosen = Style::default().fg(Color::Black).bg(Color::Cyan);
    let quiet = Style::default().fg(Color::Gray);
    let (title, mut lines, at, keys) = match panel {
        Panel::Settings { at, profile, typing, problem } => {
            let mut lines: Vec<Line> = Vec::new();
            for (i, (name, value)) in Panel::lines(profile).into_iter().enumerate() {
                let value = match typing {
                    Some(text) if i == *at => format!("{text}_"),
                    _ => value,
                };
                lines.push(Line::styled(format!(" {name:<42} {value} "), if i == *at { chosen } else { Style::default() }));
            }
            lines.extend(problem.iter().map(|p| Line::styled(format!(" {p}"), warn_style())));
            (" Settings ", lines, *at, "Up and down choose, Enter or left and right change, Esc closes")
        }
        Panel::History { at, query } => {
            let found = crate::panel::found(app, query);
            let mut lines = vec![Line::styled(format!(" Search: {query}_"), warn_style())];
            if app.history.is_none() {
                lines.push(Line::raw(" The history is turned off, so nothing you run is kept."));
            } else if found.is_empty() {
                lines.push(Line::raw(" Nothing found."));
            }
            for (i, (command, saved)) in found.iter().enumerate() {
                let command = command.replace(|c: char| c.is_control(), " ");
                lines.push(Line::styled(format!(" {} {command} ", if *saved { "*" } else { " " }), if i == *at { chosen } else { Style::default() }));
            }
            (" Commands you ran ", lines, at + 1, "Enter puts it on the line, Tab saves it, Delete forgets it, Esc closes")
        }
        Panel::Recovery { at, items, findings } => {
            let mut lines: Vec<Line> = Vec::new();
            match &*findings.lock().unwrap_or_else(|e| e.into_inner()) {
                None => lines.push(Line::styled(" Looking for what's wrong...", quiet)),
                Some(f) if f.is_empty() => lines.push(Line::styled(" Nothing stands out by itself.", quiet)),
                Some(f) => lines.extend(f.iter().map(|f| Line::styled(format!(" ! {f}"), warn_style()))),
            }
            let mut line = 0;
            for (i, item) in items.iter().enumerate() {
                if i == 0 || items[i - 1].group != item.group {
                    lines.push(Line::styled(format!(" {}", item.group), Style::default().add_modifier(Modifier::BOLD)));
                }
                if i == *at {
                    line = lines.len();
                }
                let style = if i == *at { chosen } else { Style::default() };
                lines.push(Line::styled(format!("   {} ", item.name), style));
            }
            (" Recovery ", lines, line, "Enter puts the command on the line for you to run, Esc goes to the shell")
        }
        Panel::Unlock { password, problem } => {
            let mut lines = vec![Line::raw(" Type the history's password and press Enter."), Line::raw(format!(" {}_", "•".repeat(password.chars().count())))];
            lines.extend(problem.iter().map(|p| Line::styled(format!(" {p}"), warn_style())));
            (" Your history is locked ", lines, 0, "Esc closes")
        }
    };
    let height = (lines.len() as u16 + 3).clamp(6, area.height.max(6)).min(area.height);
    let rect = RRect { x: area.x, y: area.bottom() - height, width: area.width, height };
    // Keep the chosen line in sight, and the keys always.
    let room = height.saturating_sub(3) as usize;
    let first = (at + 1).saturating_sub(room);
    lines = lines.into_iter().skip(first).take(room).collect();
    while lines.len() < room {
        lines.push(Line::raw(""));
    }
    lines.push(Line::styled(format!(" {keys}"), quiet));
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)), rect);
}

/// The bottom line: every tab (the active one highlighted), then a hint.
fn draw_status_line(frame: &mut Frame, app: &App, area: RRect, notice: Option<&str>) {
    if area.height == 0 {
        return;
    }
    let mut spans: Vec<Span> = Vec::new();
    for (i, (title, active)) in app.tab_titles().into_iter().enumerate() {
        let label = format!(" {}:{} ", i + 1, truncate(&title, 20));
        let style = if active {
            Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" "));
    }
    let hint = |text: String| Span::styled(text, Style::default().fg(Color::Yellow));
    if let Some(find) = &app.find {
        let count = match &find.error {
            Some(why) => why.clone(),
            None if find.query.is_empty() => String::new(),
            None => format!("{}/{}", if find.hits.is_empty() { 0 } else { find.current + 1 }, find.hits.len()),
        };
        spans.push(hint(format!(" Search: {}_ {count}  Enter older · Tab newer · Esc done", find.query)));
        frame.render_widget(Paragraph::new(Line::from(spans)), RRect { x: area.x, y: area.bottom() - 1, width: area.width, height: 1 });
        return;
    }
    if let Some(text) = notice {
        spans.push(hint(format!(" {text}")));
        frame.render_widget(Paragraph::new(Line::from(spans)), RRect { x: area.x, y: area.bottom() - 1, width: area.width, height: 1 });
        return;
    }
    if let Some(id) = app.active_pane_id() {
        if let Some(e) = app.ended(id) {
            spans.push(hint(format!(" Ended with code {}. Enter starts it again, Esc closes it. ", e.code.map_or("?".into(), |c| c.to_string()))));
        }
        if app.is_private(id) {
            spans.push(hint(" private ".into()));
        }
        if app.broadcast {
            spans.push(hint(" typing goes to every pane ".into()));
        }
    }
    spans.push(Span::styled(" Ctrl+B: c new tab · n/p switch · \" split · - split · / search · h history · , settings · x close", Style::default().fg(Color::DarkGray)));
    let line_area = RRect { x: area.x, y: area.bottom() - 1, width: area.width, height: 1 };
    frame.render_widget(Paragraph::new(Line::from(spans)), line_area);
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn to_ratatui_rect(r: URect, bounds: RRect) -> RRect {
    RRect {
        x: bounds.x + r.x.round() as u16,
        y: bounds.y + r.y.round() as u16,
        width: r.w.round() as u16,
        height: r.h.round() as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn draws_a_single_pane_without_panicking() {
        let app = App::new(40, 10).unwrap();
        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app, None)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        // The border title should appear somewhere in the rendered buffer.
        let content: String = buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(content.contains("pane"));
    }

    #[test]
    fn draws_split_panes_side_by_side() {
        let mut app = App::new(60, 10).unwrap();
        app.split_active(ut_ui::Direction::Horizontal, 30, 10).unwrap();
        let backend = TestBackend::new(60, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app, None)).unwrap();
        // Two panes exist in the layout; just confirm no panic and both leaves render.
        assert_eq!(app.layout.layout.leaves().len(), 2);
    }

    #[test]
    fn draws_confirmation_banner_when_prompting() {
        let mut app = App::new(40, 10).unwrap();
        for c in "rm -rf /".chars() {
            app.handle_key(ut_input::Key::Char(c), ut_input::Modifiers::none());
        }
        app.handle_key(ut_input::Key::Enter, ut_input::Modifiers::none());
        assert!(matches!(app.prompt, PromptState::Confirming { .. }));

        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app, None)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let content: String = buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(content.contains("confirm"));
    }

    #[test]
    fn panes_are_fitted_to_the_space_they_are_drawn_in() {
        let mut app = App::new_with_command("/bin/cat", &[], 80, 24).unwrap();
        let area = RRect::new(0, 0, 60, 20);
        fit_panes(&mut app, area);
        let t = app.tab.active_pane().unwrap();
        // 20 rows minus the status line and the border; 60 minus the border.
        assert_eq!((t.terminal.cols(), t.terminal.rows()), (58, 17));
        app.split_active(ut_ui::Direction::Horizontal, 10, 10).unwrap();
        fit_panes(&mut app, area);
        let widths: Vec<usize> = app.tab.panes().iter().map(|p| p.terminal.cols()).collect();
        assert_eq!(widths, vec![28, 28]);
    }

    #[test]
    fn status_line_lists_tabs() {
        let mut app = App::new_with_command("/bin/cat", &[], 40, 10).unwrap();
        app.new_tab(40, 10).unwrap();
        let backend = TestBackend::new(60, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app, None)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let last_row: String = (0..60).map(|x| buffer[(x, 9)].symbol().to_string()).collect();
        assert!(last_row.contains(" 1:") && last_row.contains(" 2:"), "{last_row}");
    }
}
