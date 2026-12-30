//! Thin binary: owns the real terminal (raw mode, alternate screen, mouse
//! capture, bracketed paste) and the crossterm event loop; all actual state
//! and logic lives in `ut_tui` (the library half of this crate), which is
//! what's unit-tested.
//!
//! Keybindings (tmux-style Ctrl+B prefix, so ordinary input always reaches
//! the shell):
//!   Ctrl+B then "  split top/bottom        Ctrl+B then -  split side by side
//!   Ctrl+B then x  close the active pane   Ctrl+B then z  zoom the active pane
//!   Ctrl+B then c  new tab                 Ctrl+B then n / p  next / previous tab
//!   Ctrl+B then 1-9  go to that tab        Ctrl+B then &  close the tab
//!   Ctrl+B then arrows  go to the pane there    Ctrl+B then Ctrl+arrows  resize it
//!   Ctrl+B then /  search (Enter: older, Tab: newer, Esc: done)
//!   Ctrl+B then [ / ]  previous / next command
//!   Ctrl+B then s  type into every pane    Ctrl+B then P  keep nothing typed here
//!   Ctrl+B then h  the commands you ran    Ctrl+B then ,  settings
//!   Ctrl+B then r  repairs, for when the desktop won't start
//!   Ctrl+B then u  reopen the closed tab   Ctrl+B then q  quit
//!   Shift+PageUp / Shift+PageDown  scroll back through history (or the wheel)
//!
//! Mouse: click a pane to focus it, drag to select (double click: word,
//! triple click: line), drag a border between panes to resize them. When a
//! program in the pane uses the mouse itself, hold Shift to select instead.
//! Selected text is copied to your clipboard through the terminal this runs
//! in (OSC 52). Paste with that terminal's own paste shortcut.
//!
//! Shell, starting folder, scrollback and the safety check follow the
//! settings made in the desktop window (`ut_profile::config_path`).
//!
//! `--recovery`, or the name `zohara-recovery`, starts with those repairs
//! and a plain shell: no settings, plugins, history or shell setup.
//!
//! `--allow-osc52` lets programs *inside* panes set the clipboard too (off
//! by default: anything you `cat` or `ssh` into could otherwise overwrite
//! what you copied).

use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode, KeyEventKind,
    KeyModifiers, MouseButton as CtButton, MouseEvent, MouseEventKind,
};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::ExecutableCommand;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::Terminal as RatatuiTerminal;
use std::io::{self, stdout, Write};
use std::time::{Duration, Instant};
use ut_input::{Key as UtKey, Modifiers as UtMods, MouseButton};
use ut_tui::{App, MouseInput, MouseKind};
use ut_ui::{Direction, Rect as URect, Side};

fn main() -> io::Result<()> {
    ut_plugin_loader::host_if_asked();
    let allow_osc52 = std::env::args().any(|a| a == "--allow-osc52");
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let (settings, mut problem) = ut_profile::ProfileService::load_or_recover(ut_profile::config_path());
    // The desktop window edits this profile.
    let profile = settings.config().profiles.get("default").cloned().unwrap_or_default();
    let allow_osc52 = allow_osc52 || profile.allow_clipboard_write.unwrap_or(false);
    let recovery = std::env::args().any(|a| a == "--recovery") || std::env::args().next().is_some_and(|a| a.ends_with("zohara-recovery"));
    let options = if recovery { ut_tui::panel::recovery_options() } else { ut_tui::panel::options(&profile) };
    let mut app = App::with_options(cols.saturating_sub(2).max(1), rows.saturating_sub(3).max(1), options)?;

    if recovery {
        problem = None;
        app.panel = Some(ut_tui::panel::recovery());
    } else {
        if profile.plugins.unwrap_or(false) {
            app.load_users_plugins();
        }
        problem = problem.or(ut_tui::panel::begin(&mut app, &profile));
    }

    enable_raw_mode()?;
    stdout().execute(EnterAlternateScreen)?;
    stdout().execute(EnableMouseCapture)?;
    stdout().execute(EnableBracketedPaste)?;
    let backend = CrosstermBackend::new(stdout());
    let mut terminal = RatatuiTerminal::new(backend)?;

    let result = run(&mut terminal, &mut app, allow_osc52, problem);

    let _ = stdout().execute(DisableBracketedPaste);
    let _ = stdout().execute(DisableMouseCapture);
    disable_raw_mode()?;
    stdout().execute(LeaveAlternateScreen)?;
    result
}

/// Mouse state that lives between events: which pane a press started in
/// (a drag keeps selecting there even when the pointer leaves it) and the
/// last click, for counting double and triple clicks.
#[derive(Default)]
struct MouseState {
    pane: Option<(u64, Rect)>,
    last_click: Option<(Instant, u16, u16, u8)>,
}

fn run(terminal: &mut RatatuiTerminal<CrosstermBackend<io::Stdout>>, app: &mut App, mut allow_osc52: bool, problem: Option<String>) -> io::Result<()> {
    let mut prefix_pending = false;
    let mut mouse = MouseState::default();
    let mut notice = problem.map(|p| (p, Instant::now()));

    loop {
        app.pump_all();
        for event in app.take_events() {
            match event {
                ut_tui::Event::Notice(text) => notice = Some((text, Instant::now())),
                ut_tui::Event::Bell { .. } => {
                    stdout().write_all(b"\x07")?;
                    stdout().flush()?;
                }
                _ => {}
            }
        }
        notice = notice.filter(|(_, at)| at.elapsed() < Duration::from_secs(8));
        let size = terminal.size()?;
        let area = Rect::new(0, 0, size.width, size.height);
        ut_tui::fit_panes(app, area);
        terminal.draw(|f| ut_tui::draw(f, app, notice.as_ref().map(|(t, _)| t.as_str())))?;

        // Programs' clipboard writes: passed to the real terminal only if
        // allowed; always drained.
        let writes = app.take_clipboard_writes();
        if allow_osc52 {
            if let Some(text) = writes.last() {
                copy_to_host_clipboard(text)?;
            }
        }

        if app.should_quit {
            return Ok(());
        }

        if !event::poll(Duration::from_millis(30))? {
            continue;
        }
        match event::read()? {
            Event::Key(key_event) => {
                if key_event.kind != KeyEventKind::Press {
                    continue;
                }
                let (code, mods) = (key_event.code, key_event.modifiers);

                if app.panel.is_some() && !app.prompt.is_prompting() {
                    if let Some((key, _)) = translate(code, mods).filter(|(_, m)| !m.ctrl && !m.alt) {
                        if app.panel_key(key) == ut_tui::panel::After::Settings {
                            let (settings, _) = ut_profile::ProfileService::load_or_recover(ut_profile::config_path());
                            allow_osc52 = settings.config().profiles.get("default").and_then(|p| p.allow_clipboard_write).unwrap_or(false);
                        }
                    }
                    continue;
                }

                if app.find.is_some() {
                    search_key(app, code);
                    continue;
                }

                if prefix_pending {
                    prefix_pending = false;
                    if let Some(side) = side(code) {
                        if mods.contains(KeyModifiers::CONTROL) {
                            app.resize_pane(side);
                        } else {
                            app.focus_side(side);
                        }
                        continue;
                    }
                    let (cols, rows) = active_size(app);
                    match code {
                        KeyCode::Char('"') => app.split_active(Direction::Vertical, cols, rows / 2)?,
                        KeyCode::Char('-') => app.split_active(Direction::Horizontal, cols / 2, rows)?,
                        KeyCode::Char('x') => app.close_active(),
                        KeyCode::Char('z') => app.zoom_active(),
                        KeyCode::Char('c') => app.new_tab(cols, rows)?,
                        KeyCode::Char('n') => app.next_tab(),
                        KeyCode::Char('p') => app.prev_tab(),
                        KeyCode::Char('&') => app.close_tab(),
                        KeyCode::Char(d @ '1'..='9') => app.select_tab(d as usize - '1' as usize),
                        KeyCode::Char('q') => app.should_quit = true,
                        KeyCode::Char(',') => app.panel = Some(ut_tui::panel::settings()),
                        KeyCode::Char('r') => app.panel = Some(ut_tui::panel::recovery()),
                        KeyCode::Char('h') => app.panel = Some(ut_tui::panel::history(app)),
                        KeyCode::Char('/') => app.find = Some(Default::default()),
                        KeyCode::Char('[') => app.jump_to_command(true),
                        KeyCode::Char(']') => app.jump_to_command(false),
                        KeyCode::Char('s') => app.broadcast = !app.broadcast && app.tab.panes().len() > 1,
                        KeyCode::Char('P') => app.toggle_private_pane(),
                        KeyCode::Char('u') => app.reopen_tab(cols, rows),
                        // Ctrl+B twice sends a real Ctrl+B to the shell.
                        KeyCode::Char('b') if mods.contains(KeyModifiers::CONTROL) => app.handle_key(UtKey::Char('b'), UtMods::ctrl()),
                        _ => {}
                    }
                    continue;
                }

                if code == KeyCode::Char('b') && mods.contains(KeyModifiers::CONTROL) {
                    prefix_pending = true;
                    continue;
                }

                if mods.contains(KeyModifiers::SHIFT) && !app.prompt.is_prompting() {
                    match code {
                        KeyCode::PageUp => {
                            app.scroll_active(app.half_page());
                            continue;
                        }
                        KeyCode::PageDown => {
                            app.scroll_active(-app.half_page());
                            continue;
                        }
                        _ => {}
                    }
                }

                // Ctrl+Shift+C reaches us only from terminals that report
                // it (most keep it for their own copy); copy the selection.
                if mods.contains(KeyModifiers::CONTROL) && mods.contains(KeyModifiers::SHIFT) && matches!(code, KeyCode::Char('c' | 'C')) {
                    if let Some(text) = app.selection_text() {
                        copy_to_host_clipboard(&text)?;
                    }
                    continue;
                }

                if let Some((key, ut_mods)) = translate(code, mods) {
                    app.handle_key(key, ut_mods);
                }
            }
            Event::Paste(text) if app.panel.is_some() => {
                for c in text.chars().filter(|c| !c.is_control()) {
                    app.panel_key(UtKey::Char(c));
                }
            }
            Event::Paste(text) => app.paste(&text),
            Event::Mouse(_) if app.panel.is_some() => {}
            Event::Mouse(ev) => {
                if let Some(text) = handle_mouse(app, &mut mouse, ev, terminal.size()?) {
                    copy_to_host_clipboard(&text)?;
                }
            }
            // A resize needs nothing here: the next loop iteration fits
            // every pane to the new size before drawing.
            _ => {}
        }
    }
}

fn side(code: KeyCode) -> Option<Side> {
    Some(match code {
        KeyCode::Left => Side::Left,
        KeyCode::Right => Side::Right,
        KeyCode::Up => Side::Up,
        KeyCode::Down => Side::Down,
        _ => return None,
    })
}

/// A key while searching: letters change what's searched for, and the hit
/// is shown by selecting it.
fn search_key(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Esc => {
            app.find = None;
            app.clear_selection();
            return;
        }
        KeyCode::Enter | KeyCode::Up => app.find_step(false),
        KeyCode::Tab | KeyCode::Down => app.find_step(true),
        KeyCode::Char(_) | KeyCode::Backspace => {
            if let Some(find) = &mut app.find {
                match code {
                    KeyCode::Char(c) => find.query.push(c),
                    _ => drop(find.query.pop()),
                }
            }
            app.run_find();
        }
        _ => return,
    }
    app.select_find();
}

/// The active pane's current size, used as a new shell's starting size
/// until the next frame fits it properly.
fn active_size(app: &App) -> (u16, u16) {
    app.tab.active_pane().map(|p| (p.terminal.cols() as u16, p.terminal.rows() as u16)).unwrap_or((80, 24))
}

fn handle_mouse(app: &mut App, state: &mut MouseState, ev: MouseEvent, size: ratatui::layout::Size) -> Option<String> {
    let area = Rect::new(0, 0, size.width, size.height);
    let (x, y) = (ev.column, ev.row);
    let mods = UtMods {
        ctrl: ev.modifiers.contains(KeyModifiers::CONTROL),
        alt: ev.modifiers.contains(KeyModifiers::ALT),
        shift: ev.modifiers.contains(KeyModifiers::SHIFT),
    };
    let button = |b: CtButton| match b {
        CtButton::Left => MouseButton::Left,
        CtButton::Middle => MouseButton::Middle,
        CtButton::Right => MouseButton::Right,
    };

    // Dragging a split border.
    if app.dragging_divider() {
        match ev.kind {
            MouseEventKind::Drag(_) => app.drag_divider(x as f32 + 0.5, y as f32 + 0.5),
            MouseEventKind::Up(_) => app.end_divider_drag(),
            _ => {}
        }
        return None;
    }

    let areas = ut_tui::pane_areas(app, area);
    let under_pointer = areas.iter().find(|(_, _, inner)| contains(*inner, x, y)).map(|(id, _, inner)| (*id, *inner));

    let kind = match ev.kind {
        MouseEventKind::Down(b) => {
            if under_pointer.is_none() {
                // On a border: maybe the line between two panes.
                let panes = ut_tui::panes_area(area);
                let bounds = URect { x: 0.0, y: 0.0, w: panes.width as f32, h: panes.height as f32 };
                if b == CtButton::Left && areas.len() > 1 && app.start_divider_drag(bounds, x as f32 + 0.5, y as f32 + 0.5, 1.0) {
                    return None;
                }
                // A click on a pane's own border focuses it.
                if let Some((id, _, _)) = areas.iter().find(|(_, outer, _)| contains(*outer, x, y)) {
                    app.focus_pane(*id);
                }
                return None;
            }
            state.pane = under_pointer;
            MouseKind::Press(button(b))
        }
        MouseEventKind::Up(b) => MouseKind::Release(button(b)),
        MouseEventKind::Drag(b) => MouseKind::Drag(button(b)),
        MouseEventKind::Moved => {
            state.pane = under_pointer;
            MouseKind::Move
        }
        MouseEventKind::ScrollUp => {
            state.pane = under_pointer;
            MouseKind::WheelUp
        }
        MouseEventKind::ScrollDown => {
            state.pane = under_pointer;
            MouseKind::WheelDown
        }
        _ => return None,
    };
    let (pane, inner) = state.pane?;

    let mut clicks = 1;
    if let MouseKind::Press(MouseButton::Left) = kind {
        let now = Instant::now();
        if let Some((at, lx, ly, n)) = state.last_click {
            if now.duration_since(at) < Duration::from_millis(400) && lx == x && ly == y {
                clicks = (n % 3) + 1;
            }
        }
        state.last_click = Some((now, x, y, clicks));
    }

    let input = MouseInput {
        pane,
        col: x.saturating_sub(inner.x) as usize,
        row: y as isize - inner.y as isize,
        kind,
        mods,
        clicks,
    };
    let copied = app.handle_mouse(input);
    if matches!(kind, MouseKind::Release(_)) {
        state.pane = None;
    }
    copied
}

fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

/// Put `text` on the clipboard of the terminal this program runs in, with
/// OSC 52 (Konsole, kitty, WezTerm, foot, Alacritty, iTerm2 and xterm with
/// it enabled all support this; elsewhere it's silently ignored).
fn copy_to_host_clipboard(text: &str) -> io::Result<()> {
    let mut out = stdout();
    write!(out, "\x1b]52;c;{}\x07", ut_grid::base64::encode(text.as_bytes()))?;
    out.flush()
}

fn translate(code: KeyCode, mods: KeyModifiers) -> Option<(UtKey, UtMods)> {
    let ut_mods = UtMods { ctrl: mods.contains(KeyModifiers::CONTROL), alt: mods.contains(KeyModifiers::ALT), shift: mods.contains(KeyModifiers::SHIFT) };
    let key = match code {
        KeyCode::Char(c) => UtKey::Char(c),
        KeyCode::Enter => UtKey::Enter,
        KeyCode::Backspace => UtKey::Backspace,
        KeyCode::Delete => UtKey::Delete,
        KeyCode::Tab => UtKey::Tab,
        KeyCode::BackTab => UtKey::Tab,
        KeyCode::Esc => UtKey::Escape,
        KeyCode::Up => UtKey::Up,
        KeyCode::Down => UtKey::Down,
        KeyCode::Left => UtKey::Left,
        KeyCode::Right => UtKey::Right,
        KeyCode::Home => UtKey::Home,
        KeyCode::End => UtKey::End,
        KeyCode::PageUp => UtKey::PageUp,
        KeyCode::PageDown => UtKey::PageDown,
        KeyCode::Insert => UtKey::Insert,
        KeyCode::F(n) => UtKey::Function(n),
        _ => return None,
    };
    // A shifted letter already arrives as its capital; don't also mark it
    // shifted, or it would no longer count as plain typing.
    let ut_mods = if matches!(key, UtKey::Char(_)) && !ut_mods.ctrl && !ut_mods.alt { UtMods::none() } else { ut_mods };
    Some((key, ut_mods))
}
