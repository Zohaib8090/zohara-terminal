//! The keyboard: which presses belong to the window, and which go to the
//! shell.

use super::GuiApp;
use crate::pages::Page;
use egui::Key as EKey;
use ut_input::{Key, Modifiers};
use ut_ui::Side;

#[derive(Default)]
pub(crate) struct Keys {
    /// Ctrl+B was pressed; the next key is a command (as in the text app).
    prefix: bool,
    /// Held down on the touch keys, for the next key.
    pub ctrl: bool,
    pub alt: bool,
    /// Text an input method is still composing.
    pub composing: String,
}

fn modifiers(m: &egui::Modifiers) -> Modifiers {
    Modifiers { ctrl: m.ctrl, alt: m.alt, shift: m.shift }
}

/// The action a shortcut stands for. Everything uses Ctrl+Shift, Ctrl+Alt
/// or a function key, so plain Ctrl keys stay the shell's.
pub(crate) fn shortcut(key: EKey, m: Modifiers) -> Option<&'static str> {
    Some(match (m.ctrl, m.alt, m.shift, key) {
        (true, false, true, EKey::T) => "new-tab",
        (true, false, true, EKey::W) => "close-tab",
        (true, false, true, EKey::U) => "reopen-tab",
        (true, false, true, EKey::Tab) => "previous-tab",
        (true, false, false, EKey::Tab) => "next-tab",
        (true, false, false, EKey::PageUp) => "previous-tab",
        (true, false, false, EKey::PageDown) => "next-tab",
        (true, false, true, EKey::N) => "new-window",
        (true, false, true, EKey::D) => "split-right",
        (true, false, true, EKey::E) => "split-down",
        (true, false, true, EKey::Enter) => "zoom",
        (true, false, true, EKey::Q) => "close-pane",
        (true, false, true, EKey::A) => "select-all",
        (true, false, true, EKey::F) => "find",
        (true, false, true, EKey::PageUp) => "previous-command",
        (true, false, true, EKey::PageDown) => "next-command",
        (true, false, true, EKey::P) => "palette",
        (true, false, true, EKey::H) => "page-history",
        (true, false, false, EKey::Comma) => "page-settings",
        (true, false, _, EKey::Plus | EKey::Equals) => "larger",
        (true, false, false, EKey::Minus) => "smaller",
        (true, false, false, EKey::Num0) => "normal-size",
        (false, false, false, EKey::F11) => "full-screen",
        _ => return None,
    })
}

fn side(key: EKey) -> Option<Side> {
    Some(match key {
        EKey::ArrowLeft => Side::Left,
        EKey::ArrowRight => Side::Right,
        EKey::ArrowUp => Side::Up,
        EKey::ArrowDown => Side::Down,
        _ => return None,
    })
}

impl GuiApp {
    pub(crate) fn input(&mut self, ctx: &egui::Context, on_edge: bool) {
        let events = ctx.input(|i| i.raw.events.clone());
        let (now, held) = ctx.input(|i| (i.time, i.modifiers));
        // A text field has the keyboard: only the window's shortcuts work.
        let typing = self.palette.is_open || self.renaming.is_some() || ctx.memory(|m| m.focused().is_some_and(|f| f != super::terminal_id()));
        for event in &events {
            match event {
                // egui turns Ctrl+C / Ctrl+X / Ctrl+V (with or without
                // Shift) into these three events and sends no key event,
                // so this is the only place those keys can be seen.
                // Ctrl+Shift+C always copies; plain Ctrl+C copies when
                // text is selected and is the shell's interrupt otherwise.
                egui::Event::Copy if !typing => match self.app.selection_text() {
                    Some(text) => {
                        self.copy(ctx, text);
                        if !held.shift {
                            self.app.clear_selection();
                        }
                    }
                    None if !held.shift => self.send_key(ctx, Key::Char('c'), Modifiers::ctrl()),
                    None => {}
                },
                egui::Event::Cut if !typing => self.send_key(ctx, Key::Char('x'), Modifiers::ctrl()),
                // Ctrl+Shift+V pastes (through the paste check); plain
                // Ctrl+V is the shell's own key (quoted insert in bash).
                egui::Event::Paste(text) if !typing => {
                    if held.shift || self.mouse.pasting {
                        self.app.paste(text);
                    } else {
                        self.send_key(ctx, Key::Char('v'), Modifiers::ctrl());
                    }
                    self.mouse.pasting = false;
                }
                egui::Event::Text(text) if !typing => {
                    for c in text.chars() {
                        self.send_key(ctx, Key::Char(c), Modifiers::none());
                    }
                }
                egui::Event::Ime(ime) if !typing => match ime {
                    egui::ImeEvent::Preedit(text) => self.keys.composing = text.clone(),
                    egui::ImeEvent::Commit(text) => {
                        self.keys.composing.clear();
                        for c in text.chars() {
                            self.send_key(ctx, Key::Char(c), Modifiers::none());
                        }
                    }
                    _ => self.keys.composing.clear(),
                },
                egui::Event::Key { key, pressed: true, modifiers: m, .. } => self.key(ctx, *key, modifiers(m), typing),
                egui::Event::PointerButton { .. } | egui::Event::PointerMoved(_) | egui::Event::MouseWheel { .. } if !on_edge => self.pointer(ctx, event, now),
                egui::Event::Screenshot { image, .. } => self.save_picture(image),
                _ => {}
            }
        }
    }

    fn key(&mut self, ctx: &egui::Context, key: EKey, m: Modifiers, typing: bool) {
        // A question about the window itself takes y, n and Esc.
        if self.question.is_some() && !typing {
            match key {
                EKey::Y | EKey::Enter => self.answer(ctx, true),
                EKey::N | EKey::Escape => self.answer(ctx, false),
                _ => {}
            }
            return;
        }
        let asking = self.app.prompt.is_prompting();
        if let Some(action) = shortcut(key, m).filter(|_| !asking) {
            match action {
                "page-history" => self.toggle_page(ctx, Page::History),
                "page-settings" => self.toggle_page(ctx, Page::Settings),
                "find" if self.app.find.is_some() => self.close_find(ctx),
                "palette" if self.palette.is_open => self.palette.is_open = false,
                _ => self.act(ctx, action),
            }
            return;
        }
        if typing {
            if key == EKey::Escape && !self.palette.is_open && self.renaming.is_none() {
                if self.app.find.is_some() {
                    self.close_find(ctx);
                } else {
                    self.close_sheet(ctx);
                }
            }
            return;
        }
        if !asking && m.ctrl {
            if let Some(side) = side(key) {
                match (m.shift, m.alt) {
                    (true, false) => return self.app.focus_side(side),
                    (false, true) => return self.app.resize_pane(side),
                    _ => {}
                }
            }
        }
        if !asking && m.alt && !m.ctrl && !m.shift {
            if let Some(n) = key.name().parse::<usize>().ok().filter(|n| (1..=9).contains(n)) {
                return self.app.select_tab(n - 1);
            }
        }
        if !asking && m.shift && !m.ctrl && !m.alt {
            match key {
                EKey::PageUp => return self.app.scroll_active(self.app.half_page()),
                EKey::PageDown => return self.app.scroll_active(-self.app.half_page()),
                _ => {}
            }
        }
        let Some(k) = translate(key) else { return };
        // Plain letters arrive as text too; only what Ctrl or Alt makes of
        // them is taken here.
        if matches!(k, Key::Char(_)) && !m.ctrl && !m.alt {
            return;
        }
        self.send_key(ctx, k, m);
    }

    /// A key for the shell, or for the Ctrl+B commands the text front end
    /// has too.
    pub(crate) fn send_key(&mut self, ctx: &egui::Context, key: Key, mut m: Modifiers) {
        m.ctrl |= std::mem::take(&mut self.keys.ctrl);
        m.alt |= std::mem::take(&mut self.keys.alt);
        if self.app.prompt.is_prompting() {
            self.app.handle_key(key, m);
            return;
        }
        if std::mem::take(&mut self.keys.prefix) {
            let action = match key {
                Key::Char('b') if m.ctrl => return self.app.handle_key(key, m),
                Key::Char(d @ '1'..='9') => return self.app.select_tab(d as usize - '1' as usize),
                Key::Char('"') => "split-down",
                Key::Char('-') => "split-right",
                Key::Char('x') => "close-pane",
                Key::Char('z') => "zoom",
                Key::Char('c') => "new-tab",
                Key::Char('n') => "next-tab",
                Key::Char('p') => "previous-tab",
                Key::Char('&') => "close-tab",
                Key::Char('q') => "quit",
                _ => return,
            };
            return self.act(ctx, action);
        }
        if key == Key::Char('b') && m.ctrl && !m.alt {
            self.keys.prefix = true;
            return;
        }
        self.app.handle_key(key, m);
    }
}

fn translate(key: EKey) -> Option<Key> {
    Some(match key {
        EKey::Enter => Key::Enter,
        EKey::Backspace => Key::Backspace,
        EKey::Delete => Key::Delete,
        EKey::Tab => Key::Tab,
        EKey::Escape => Key::Escape,
        EKey::ArrowUp => Key::Up,
        EKey::ArrowDown => Key::Down,
        EKey::ArrowLeft => Key::Left,
        EKey::ArrowRight => Key::Right,
        EKey::Home => Key::Home,
        EKey::End => Key::End,
        EKey::PageUp => Key::PageUp,
        EKey::PageDown => Key::PageDown,
        EKey::Insert => Key::Insert,
        EKey::Space => Key::Char(' '),
        // The other keys go by the sign on them: "F5", "C", "[".
        other => {
            if let Some(n) = other.name().strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
                return (n <= 12).then_some(Key::Function(n));
            }
            let sign = other.symbol_or_name();
            let mut chars = sign.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii() => Key::Char(c.to_ascii_lowercase()),
                (Some('−'), None) => Key::Char('-'),
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ctrl_letters_stay_the_shells() {
        for key in [EKey::A, EKey::C, EKey::D, EKey::E, EKey::F, EKey::H, EKey::N, EKey::P, EKey::Q, EKey::R, EKey::T, EKey::U, EKey::W, EKey::Z, EKey::L] {
            assert_eq!(shortcut(key, Modifiers::ctrl()), None, "Ctrl+{}", key.name());
            assert!(matches!(translate(key), Some(Key::Char(_))));
        }
    }

    #[test]
    fn keys_go_by_their_sign() {
        assert_eq!(translate(EKey::OpenBracket), Some(Key::Char('[')));
        assert_eq!(translate(EKey::Backslash), Some(Key::Char('\\')));
        assert_eq!(translate(EKey::Minus), Some(Key::Char('-')));
        assert_eq!(translate(EKey::F5), Some(Key::Function(5)));
        assert_eq!(translate(EKey::F), Some(Key::Char('f')));
    }

    #[test]
    fn every_shortcut_is_an_action_that_exists() {
        let known: Vec<&str> = super::super::work::ACTIONS.iter().map(|a| a.0).chain(Page::ALL.iter().map(|p| p.id())).chain(["palette"]).collect();
        for key in EKey::ALL {
            for n in 0..8 {
                let (ctrl, alt, shift) = (n & 1 > 0, n & 2 > 0, n & 4 > 0);
                if let Some(id) = shortcut(*key, Modifiers { ctrl, alt, shift }) {
                    assert!(known.contains(&id), "{id}");
                }
            }
        }
    }
}
