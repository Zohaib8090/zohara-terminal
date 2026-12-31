//! The one question asked at the first start, and once after an update to
//! a version that has it: which style of shortcuts.

use super::GuiApp;
use crate::lang::{is_rtl, raw, t};
use crate::look::c32;
use crate::widgets::*;
use egui::{pos2, vec2, FontId, RichText, Sense, Stroke, Ui};
use ut_input::shortcuts::{Shortcuts, Style};

impl GuiApp {
    /// Until this is answered the keys are the ones they always were.
    pub(crate) fn asks_for_style(&self) -> bool {
        self.settings.shortcuts.is_none() && !self.safe && (self.demo_welcome || !self.demo.is_running())
    }

    pub(crate) fn welcome(&mut self, ctx: &egui::Context) {
        if !self.asks_for_style() {
            return;
        }
        let screen = ctx.screen_rect();
        let width = (screen.width() - 48.0).min(620.0);
        let mut chosen = None;
        egui::Area::new("welcome".into()).order(egui::Order::Foreground).fixed_pos(pos2(screen.center().x - width / 2.0, screen.top() + 64.0)).show(ctx, |ui| {
            let v = ui.visuals().clone();
            egui::Frame::none().fill(v.window_fill).stroke(v.window_stroke).rounding(10.0).shadow(v.window_shadow).inner_margin(egui::Margin::symmetric(24.0, 20.0)).show(ui, |ui| {
                ui.set_width(width - 48.0);
                ui.style_mut().interaction.selectable_labels = false;
                // A small window shows it whole by scrolling.
                let room = screen.height() - 130.0;
                egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| down(ui, |ui| {
                    ui.label(RichText::new(t("Which shortcuts do you want?")).size(20.0));
                    note(ui, "You can switch or change every key later, in Settings under Keys.");
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.x = 28.0;
                    ui.columns(2, |columns| {
                        for (i, style) in Style::ALL.into_iter().enumerate() {
                            // The first one is where reading starts.
                            let column = &mut columns[if is_rtl() { 1 - i } else { i }];
                            column.spacing_mut().item_spacing.x = 8.0;
                            if down(column, |ui| self.style_column(ui, style)) {
                                chosen = Some(style);
                            }
                        }
                    });
                }));
            });
        });
        // Esc keeps the keys as they are, and counts as an answer.
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            chosen = Some(Style::Linux);
        }
        if let Some(style) = chosen {
            self.settings.shortcuts = Some(style.id().into());
            self.demo_welcome = false;
            self.perform(ctx, crate::pages::Do::Settings(true));
            ctx.memory_mut(|m| m.request_focus(super::terminal_id()));
        }
    }

    fn style_column(&self, ui: &mut Ui, style: Style) -> bool {
        let keys = Shortcuts::new(style, &Default::default());
        let (title, words, button) = match style {
            Style::Linux => ("Linux", "As in other terminals on Linux. Ctrl+C always stops a program, so copying is Ctrl+Shift+C.", "Use the Linux keys"),
            Style::Windows => ("Windows", "Ctrl+C copies while text is selected and stops a program when none is. Ctrl+V pastes.", "Use the Windows keys"),
        };
        ui.label(RichText::new(title).size(16.0));
        ui.add_space(4.0);
        for action in ["copy", "paste", "new-tab", "split-right", "split-down", "tab-1"] {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let p = ui.painter();
            let (near, start, far, end) = if is_rtl() {
                (rect.right_center(), egui::Align2::RIGHT_CENTER, rect.left_center(), egui::Align2::LEFT_CENTER)
            } else {
                (rect.left_center(), egui::Align2::LEFT_CENTER, rect.right_center(), egui::Align2::RIGHT_CENTER)
            };
            p.text(near, start, t(crate::pages::keys::name_of(action)), FontId::proportional(13.5), c32(self.theme.window_text));
            p.text(far, end, keys.text(action), FontId::monospace(12.5), c32(self.theme.accent));
            p.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0_f32, c32(self.theme.line())));
        }
        ui.add_space(8.0);
        let top = ui.cursor().top();
        let color = muted(ui);
        paragraph(ui, raw(words), color, 12.5);
        // Both buttons on one line, whatever the length of the words above.
        ui.add_space((top + 62.0 - ui.cursor().top()).max(6.0));
        ui.add_sized(vec2(ui.available_width(), 34.0), egui::Button::new(t(button))).clicked()
    }
}
