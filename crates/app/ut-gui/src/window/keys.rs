//! The keyboard: which presses belong to the window, and which go to the
//! shell.

use super::GuiApp;
use crate::pages::{Do, Page};
use egui::Key as EKey;
use ut_input::shortcuts::Shortcut;
use ut_input::{Key, Modifiers};

#[derive(Default)]
pub(crate) struct Keys {
    /// The tmux key (Ctrl+B) was pressed; the next key is a command (as in the text app).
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

/// Actions that would get in the way of editing text in a field, where
/// these keys move the cursor, copy and paste.
fn is_for_terminal(action: &str) -> bool {
    matches!(action, "copy" | "paste" | "select-all" | "scroll-up" | "scroll-down" | "tmux-keys") || ["focus-", "resize-", "tab-"].iter().any(|p| action.starts_with(p))
}

impl GuiApp {
    pub(crate) fn input(&mut self, ctx: &egui::Context, on_edge: bool) {
        let events = ctx.input(|i| i.raw.events.clone());
        let (now, held) = ctx.input(|i| (i.time, i.modifiers));
        // A text field has the keyboard: only the window's shortcuts work.
        let typing = self.palette.is_open || self.renaming.is_some() || ctx.memory(|m| m.focused().is_some_and(|f| f != super::terminal_id()));
        for event in &events {
            // egui turns Ctrl with C, X and V (with or without Shift and
            // Alt) into these events and sends no key event for them.
            let letter = |c| (Key::Char(c), Modifiers { ctrl: true, ..modifiers(&held) });
            if self.pages.keys.is_recording() {
                let pressed = match event {
                    egui::Event::Copy => Some(letter('c')),
                    egui::Event::Cut => Some(letter('x')),
                    egui::Event::Paste(_) => Some(letter('v')),
                    egui::Event::Key { key, pressed: true, modifiers: m, .. } => translate(*key).map(|k| (k, modifiers(m))),
                    _ => None,
                };
                if let Some((key, m)) = pressed {
                    if self.pages.keys.press(Shortcut::new(key, m), &mut self.settings) {
                        self.perform(ctx, Do::Settings(true));
                    }
                    // Esc or Enter mustn't also act on what's drawn next.
                    ctx.input_mut(|i| i.events.clear());
                    return;
                }
                continue;
            }
            match event {
                egui::Event::Copy | egui::Event::Cut if !typing => {
                    let (key, m) = letter(if *event == egui::Event::Copy { 'c' } else { 'x' });
                    if !self.shortcut(ctx, key, m, typing, None) {
                        self.send_key(ctx, key, m);
                    }
                }
                egui::Event::Paste(text) if !typing => {
                    let (key, m) = letter('v');
                    if std::mem::take(&mut self.mouse.pasting) {
                        self.app.paste(text);
                    } else if !self.shortcut(ctx, key, m, typing, Some(text)) {
                        self.send_key(ctx, key, m);
                    }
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
        if translate(key).is_some_and(|k| self.shortcut(ctx, k, m, typing, None)) {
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
        let Some(k) = translate(key) else { return };
        // Plain letters arrive as text too; only what Ctrl or Alt makes of
        // them is taken here.
        if matches!(k, Key::Char(_)) && !m.ctrl && !m.alt {
            return;
        }
        self.send_key(ctx, k, m);
    }

    /// Do what a key stands for. False if it stands for nothing here, and
    /// is the shell's. `pasted` is the clipboard's text, if it came along.
    fn shortcut(&mut self, ctx: &egui::Context, key: Key, m: Modifiers, typing: bool, pasted: Option<&str>) -> bool {
        let Some(action) = self.shortcuts.action(key, m).filter(|a| *a != "tmux-keys" && !(typing && is_for_terminal(a))) else { return false };
        // A question is answered first; only copying is always possible.
        if self.app.prompt.is_prompting() && action != "copy" {
            return false;
        }
        match action {
            "copy" => match self.app.selection_text() {
                Some(text) => {
                    self.copy(ctx, text);
                    // Pressed again, Ctrl+C then stops the program.
                    if m == Modifiers::ctrl() {
                        self.app.clear_selection();
                    }
                }
                None => return m != Modifiers::ctrl(),
            },
            "paste" => match pasted {
                Some(text) => self.app.paste(text),
                None => self.request_paste(ctx),
            },
            "page-history" => self.toggle_page(ctx, Page::History),
            "page-settings" => self.toggle_page(ctx, Page::Settings),
            "page-keys" => self.toggle_page(ctx, Page::Keys),
            "find" if self.app.find.is_some() => self.close_find(ctx),
            "palette" if self.palette.is_open => self.palette.is_open = false,
            _ => self.act(ctx, action),
        }
        true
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
                _ if self.shortcuts.action(key, m) == Some("tmux-keys") => return self.app.handle_key(key, m),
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
        if self.shortcuts.action(key, m) == Some("tmux-keys") {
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
    fn keys_go_by_their_sign() {
        assert_eq!(translate(EKey::OpenBracket), Some(Key::Char('[')));
        assert_eq!(translate(EKey::Backslash), Some(Key::Char('\\')));
        assert_eq!(translate(EKey::Minus), Some(Key::Char('-')));
        assert_eq!(translate(EKey::F5), Some(Key::Function(5)));
        assert_eq!(translate(EKey::F), Some(Key::Char('f')));
    }

    #[test]
    fn every_key_a_style_uses_can_be_pressed() {
        use ut_input::shortcuts::{Shortcuts, Style, ACTIONS};
        let possible: Vec<Key> = EKey::ALL.iter().filter_map(|k| translate(*k)).collect();
        for style in Style::ALL {
            let keys = Shortcuts::new(style, &Default::default());
            for (_, id, _) in ACTIONS {
                for k in keys.of(id) {
                    assert!(possible.contains(&k.key), "{k}");
                }
            }
        }
    }

    #[test]
    fn every_shortcut_is_an_action_that_exists() {
        let known: Vec<&str> = super::super::work::ACTIONS.iter().map(|a| a.0).chain(Page::ALL.iter().map(|p| p.id())).chain(["palette"]).collect();
        for (_, id, _) in ut_input::shortcuts::ACTIONS {
            assert!(known.contains(id) || is_for_terminal(id), "{id}");
        }
    }
}
