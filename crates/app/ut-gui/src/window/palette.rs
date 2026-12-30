//! "Do anything by name": actions, pages, tabs, other computers,
//! workflows, files in this folder and earlier commands in one list.

use super::work::ACTIONS;
use super::GuiApp;
use crate::lang::{shown, t};
use crate::look::c32;
use crate::pages::{Do, Page};
use crate::widgets::muted;
use egui::{pos2, vec2, FontId, Key, RichText, Sense};
use std::path::Path;
use ut_palette::{Category, Palette, PaletteItem, PaletteState};

#[derive(Default)]
pub(crate) struct PaletteUi {
    pub is_open: bool,
    palette: Palette,
    state: PaletteState,
    text: String,
    filled: bool,
}

impl PaletteUi {
    pub fn open(&mut self) {
        self.is_open = true;
        self.filled = false;
        self.text.clear();
        self.state.clear();
    }

    pub fn search(&mut self, text: &str) {
        self.text = text.to_string();
        self.state.set_query(text);
    }
}

/// The word shown for where an entry comes from.
fn kind(c: Category) -> &'static str {
    match c {
        Category::Tab => "tab",
        Category::SshHost => "other computer",
        Category::Workflow => "workflow",
        Category::File => "file",
        Category::History => "earlier command",
        Category::Setting => "page",
        _ => "",
    }
}

impl GuiApp {
    fn palette_items(&mut self) -> Vec<PaletteItem> {
        let mut items: Vec<PaletteItem> = ACTIONS
            .iter()
            .map(|(id, name, words)| words.split_whitespace().fold(PaletteItem::new(*id, *name, Category::Action), PaletteItem::with_keyword))
            .collect();
        items.extend(Page::ALL.iter().map(|p| PaletteItem::new(p.id(), p.name(), Category::Setting)));
        items.extend(self.app.tab_titles().iter().enumerate().map(|(i, (title, _))| PaletteItem::new(format!("tab:{i}"), title.clone(), Category::Tab)));
        items.extend(self.pages.ssh.hosts().iter().map(|h| PaletteItem::new(format!("ssh:{}", h.alias), h.alias.clone(), Category::SshHost)));
        items.extend(self.pages.workflows.list(&self.files).iter().enumerate().map(|(i, w)| PaletteItem::new(format!("flow:{i}"), w.name.clone(), Category::Workflow)));
        if let Some(folder) = self.app.active_folder() {
            let files = std::fs::read_dir(&folder).into_iter().flatten().flatten().take(400);
            items.extend(files.filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).map(|n| PaletteItem::new(format!("file:{folder}/{n}"), n, Category::File)));
        }
        if let Some(h) = &self.app.history {
            let mut seen = std::collections::HashSet::new();
            let recent = h.history.all().iter().rev().filter(|e| !e.private && seen.insert(e.command.as_str())).take(300);
            items.extend(recent.map(|e| PaletteItem::new(format!("run:{}", e.command), e.command.clone(), Category::History)));
        }
        items
    }

    fn choose(&mut self, ctx: &egui::Context, id: &str) {
        match id.split_once(':') {
            Some(("tab", i)) => self.app.select_tab(i.parse().unwrap_or(0)),
            Some(("ssh", alias)) => self.perform(ctx, crate::pages::ssh::connect(alias)),
            Some(("flow", i)) => {
                let Some(w) = i.parse().ok().and_then(|i: usize| self.pages.workflows.list(&self.files).get(i).cloned()) else { return };
                let mut out = Vec::new();
                self.pages.workflows.begin(&w, &mut out);
                if out.is_empty() {
                    // It has values to fill in first.
                    self.sheet = Some(Page::Workflows);
                }
                for d in out {
                    self.perform(ctx, d);
                }
            }
            Some(("file", path)) => {
                let verb = if Path::new(path).is_dir() { "cd " } else { "" };
                let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
                self.perform(ctx, Do::Type(format!("{verb}{}", ut_links::shell_quote(&name))));
            }
            Some(("run", command)) => self.perform(ctx, Do::Type(command.to_string())),
            _ => self.act(ctx, id),
        }
    }

    pub(crate) fn draw_palette(&mut self, ctx: &egui::Context) {
        if !self.palette.is_open {
            return;
        }
        if !std::mem::replace(&mut self.palette.filled, true) {
            let items = self.palette_items();
            self.palette.palette.set_items(items);
        }
        // Taken before the text field can: it would move its own cursor.
        let (up, down, enter, escape) = ctx.input_mut(|i| {
            let mut took = |k| i.consume_key(egui::Modifiers::NONE, k);
            (took(Key::ArrowUp), took(Key::ArrowDown), took(Key::Enter), took(Key::Escape))
        });
        let visible: Vec<PaletteItem> = self.palette.state.visible_items(&self.palette.palette).into_iter().take(200).cloned().collect();
        if up {
            self.palette.state.move_up();
        }
        if down {
            self.palette.state.move_down(visible.len());
        }
        let mut chosen = None;
        let selected = self.palette.state.selected_index().min(visible.len().saturating_sub(1));
        let screen = ctx.screen_rect();
        let width = (screen.width() - 40.0).min(560.0);
        egui::Area::new("palette".into()).order(egui::Order::Foreground).fixed_pos(pos2(screen.center().x - width / 2.0, screen.top() + 58.0)).show(ctx, |ui| {
            let v = ui.visuals().clone();
            egui::Frame::none().fill(v.window_fill).stroke(v.window_stroke).rounding(10.0).shadow(v.window_shadow).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                let text = egui::TextEdit::singleline(&mut self.palette.text).frame(false).font(FontId::proportional(17.0)).hint_text(t("What do you want to do?")).margin(vec2(16.0, 12.0)).desired_width(width);
                let r = ui.add(text);
                r.request_focus();
                if r.changed() {
                    self.palette.state.set_query(self.palette.text.clone());
                }
                crate::widgets::separator(ui);
                egui::ScrollArea::vertical().max_height((screen.height() - 170.0).clamp(120.0, 380.0)).show(ui, |ui| {
                    if visible.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new(format!("    {}", t("Nothing found."))).color(muted(ui)));
                        ui.add_space(8.0);
                    }
                    for (i, item) in visible.iter().enumerate() {
                        let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
                        if i == selected {
                            ui.painter().rect_filled(rect, 0.0, v.selection.bg_fill);
                            if up || down {
                                r.scroll_to_me(None);
                            }
                        } else if r.hovered() {
                            ui.painter().rect_filled(rect, 0.0, v.faint_bg_color);
                        }
                        let own = matches!(item.category, Category::Action | Category::Setting);
                        let (font, label) = if item.category == Category::History { (FontId::monospace(13.0), item.label.clone()) } else { (FontId::proportional(14.5), if own { shown(crate::lang::raw_any(&item.label)) } else { item.label.clone() }) };
                        let mut job = egui::text::LayoutJob::simple_singleline(label, font, v.widgets.noninteractive.fg_stroke.color);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 160.0);
                        let galley = ui.fonts(|f| f.layout_job(job));
                        ui.painter().galley(pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0), galley, v.text_color());
                        ui.painter().text(rect.right_center() - vec2(16.0, 0.0), egui::Align2::RIGHT_CENTER, t(kind(item.category)), FontId::proportional(12.0), c32(self.theme.muted()));
                        if r.clicked() {
                            chosen = Some(item.id.clone());
                        }
                    }
                });
            });
        });
        if enter {
            chosen = visible.get(selected).map(|i| i.id.clone());
        }
        let outside = ctx.input(|i| i.pointer.any_pressed()) && !ctx.is_pointer_over_area();
        if chosen.is_some() || escape || outside {
            self.palette.is_open = false;
            ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
        }
        if let Some(id) = chosen {
            self.palette.palette.record_used(&id);
            self.choose(ctx, &id);
        }
    }
}
