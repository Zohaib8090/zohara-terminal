//! Driving the window without a person, for checking it on a machine with
//! no screen: `scripts/screenshots.sh` uses this to take its pictures.
//!
//! A script is a list of steps: `type:TEXT` (and Enter), `keys:TEXT`,
//! `color:N` (the tab's), `do:ACTION` (an id from the menu or the palette), `wait:FRAMES`,
//! `press:Ctrl+T` (a key press), `welcome` (the first question), `palette:TEXT`, `find:TEXT`, `size:WxH`, `click:X,Y`, `menu:X,Y`.

use super::GuiApp;
use std::collections::VecDeque;
use std::path::PathBuf;
use ut_input::{Key, Modifiers};

#[derive(Default)]
pub struct Demo {
    steps: VecDeque<String>,
    picture: Option<PathBuf>,
    wait: u32,
    asked: bool,
}

impl Demo {
    pub fn new(steps: Vec<String>, picture: Option<PathBuf>) -> Self {
        // The fonts and the first prompt need a moment.
        Demo { steps: steps.into(), picture, wait: 25, asked: false }
    }

    pub(crate) fn is_running(&self) -> bool {
        !self.steps.is_empty() || self.picture.is_some()
    }
}

impl GuiApp {
    pub(crate) fn play_demo(&mut self, ctx: &egui::Context) {
        if !self.demo.is_running() {
            return;
        }
        if self.demo.wait > 0 {
            self.demo.wait -= 1;
            return;
        }
        let Some(step) = self.demo.steps.pop_front() else {
            if !std::mem::replace(&mut self.demo.asked, true) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
            return;
        };
        self.demo.wait = 12;
        let (what, rest) = step.split_once(':').unwrap_or((&step, ""));
        let pointer = |rest: &str, button| {
            let (x, y) = rest.split_once(',').unwrap_or(("0", "0"));
            let pos = egui::pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
            ctx.input_mut(|i| {
                i.events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    i.events.push(egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() });
                }
            });
        };
        match what {
            "type" | "keys" => {
                for c in rest.chars() {
                    self.app.handle_key(Key::Char(c), Modifiers::none());
                }
                if what == "type" {
                    self.app.handle_key(Key::Enter, Modifiers::none());
                }
            }
            // A key press as the window gets it, such as "press:Ctrl+Plus".
            "press" => {
                let mut modifiers = egui::Modifiers::NONE;
                let mut key = None;
                for part in rest.split('+') {
                    match part {
                        "Ctrl" => modifiers.ctrl = true,
                        "Shift" => modifiers.shift = true,
                        "Alt" => modifiers.alt = true,
                        name => key = egui::Key::from_name(name),
                    }
                }
                modifiers.command = modifiers.ctrl;
                if let Some(key) = key {
                    let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
                    ctx.input_mut(|i| {
                        i.modifiers = modifiers;
                        i.events.push(event.clone());
                        i.raw.events.push(event);
                    });
                }
            }
            "color" => self.app.set_tab_color(self.app.active_tab_index(), rest.parse().ok()),
            "welcome" => self.demo_welcome = true,
            "do" => self.act(ctx, rest),
            "wait" => self.demo.wait = rest.parse().unwrap_or(30),
            "palette" => {
                self.palette.open();
                self.palette.search(rest);
            }
            "find" => {
                self.act(ctx, "find");
                self.find_text = rest.to_string();
                if let Some(f) = &mut self.app.find {
                    f.query = rest.to_string();
                }
                self.app.run_find();
            }
            "size" => {
                if let Some((w, h)) = rest.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
                }
            }
            "click" => pointer(rest, egui::PointerButton::Primary),
            "menu" => pointer(rest, egui::PointerButton::Secondary),
            _ => eprintln!("unknown step: {step}"),
        }
    }

    pub(crate) fn save_picture(&mut self, image: &egui::ColorImage) {
        let Some(path) = self.demo.picture.take() else { return };
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
        let saved = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, bytes).is_some_and(|i| i.save(&path).is_ok());
        self.app.hang_up_all();
        std::process::exit(i32::from(!saved));
    }
}
