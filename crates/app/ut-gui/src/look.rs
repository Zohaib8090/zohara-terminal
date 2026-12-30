//! Turns a [`Theme`] into egui's colours, sizes and fonts.
//!
//! egui's stock look (its own font, grey pills, blue glow) would make this
//! window stand out next to Zohara's other apps, so everything visible is
//! set here: flat fills, the desktop's interface font, Zohara's accent.

use egui::{Color32, FontData, FontDefinitions, FontFamily, Rounding, Stroke};
use std::process::Command;
use ut_theme::{Rgb, Theme};

pub fn c32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// Apply `theme` to every widget.
pub fn apply(ctx: &egui::Context, theme: &Theme, reduced_motion: bool) {
    let text = c32(theme.window_text);
    let muted = c32(theme.muted());
    let raised = c32(theme.raised());
    let line = c32(theme.line());
    let accent = c32(theme.accent);
    let on_accent = if theme.accent.is_dark() { Color32::WHITE } else { Color32::from_rgb(0x12, 0x12, 0x14) };

    let mut v = if theme.is_dark() { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.override_text_color = None;
    v.panel_fill = c32(theme.window);
    v.window_fill = c32(theme.window);
    v.window_stroke = Stroke::new(1.0_f32, line);
    v.window_rounding = Rounding::same(12.0);
    v.menu_rounding = Rounding::same(10.0);
    v.window_shadow = egui::epaint::Shadow { offset: egui::vec2(0.0, 6.0), blur: 22.0, spread: 0.0, color: Color32::from_black_alpha(90) };
    v.popup_shadow = v.window_shadow;
    v.extreme_bg_color = c32(theme.background);
    v.faint_bg_color = raised;
    v.code_bg_color = c32(theme.background);
    v.hyperlink_color = accent;
    v.warn_fg_color = c32(theme.warning());
    v.error_fg_color = c32(theme.danger());
    v.selection.bg_fill = c32(theme.selection);
    v.selection.stroke = Stroke::new(1.0_f32, c32(theme.foreground));

    let round = Rounding::same(8.0);
    for (w, fill, stroke, fg) in [
        (&mut v.widgets.noninteractive, c32(theme.window), line, text),
        (&mut v.widgets.inactive, raised, Color32::TRANSPARENT, text),
        (&mut v.widgets.hovered, c32(theme.window.mix(theme.window_text, 0.15)), Color32::TRANSPARENT, text),
        (&mut v.widgets.open, c32(theme.window.mix(theme.window_text, 0.15)), line, text),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0_f32, stroke);
        w.fg_stroke = Stroke::new(1.0_f32, fg);
        w.rounding = round;
        w.expansion = 0.0;
    }
    let active = &mut v.widgets.active;
    active.bg_fill = accent;
    active.weak_bg_fill = accent;
    active.bg_stroke = Stroke::NONE;
    active.fg_stroke = Stroke::new(1.0_f32, on_accent);
    active.rounding = round;
    active.expansion = 0.0;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, line);
    let _ = muted;

    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.animation_time = if reduced_motion { 0.0 } else { 0.09 };
        s.url_in_tooltip = true;
    });
}

/// Ask fontconfig for the file of the font that best matches `pattern`.
fn font_file(pattern: &str) -> Option<(Vec<u8>, u32)> {
    let out = Command::new("fc-match").args(["-f", "%{file}\t%{index}", pattern]).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let (path, index) = text.split_once('\t')?;
    // Some CJK collections are tens of megabytes; loading one would cost
    // more memory than the rest of the app.
    if std::fs::metadata(path).ok()?.len() > 40 * 1024 * 1024 {
        return None;
    }
    // The upper half of fontconfig's index names a variable font's instance.
    Some((std::fs::read(path).ok()?, index.trim().parse::<u32>().unwrap_or(0) & 0xffff))
}

/// Installed fixed-width font families, for the settings screen.
pub fn monospace_families() -> Vec<String> {
    let Ok(out) = Command::new("fc-list").args([":spacing=mono", "family"]).output() else { return Vec::new() };
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split(',').next())
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Install the interface font, the terminal font (`mono` is a family name
/// from the settings, or `None` for the desktop's own) and fonts for
/// scripts those two don't cover. Anything missing falls back to the fonts
/// built into egui, so the app always has text.
pub fn install_fonts(ctx: &egui::Context, mono: Option<&str>) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, pattern: &str, families: &[(FontFamily, bool)]| {
        let Some((bytes, index)) = font_file(pattern) else { return };
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        fonts.font_data.insert(name.to_string(), data);
        for (family, first) in families {
            let list = fonts.families.entry(family.clone()).or_default();
            if *first {
                list.insert(0, name.to_string());
            } else {
                list.push(name.to_string());
            }
        }
    };
    add("ui", "sans-serif", &[(FontFamily::Proportional, true)]);
    let mono_pattern = mono.map(|m| format!("{m}:spacing=mono")).unwrap_or_else(|| "monospace".into());
    add("mono", &mono_pattern, &[(FontFamily::Monospace, true)]);
    // Letters in their joined shapes, which is how `ut-bidi` hands over
    // Arabic text. U+FBA6 and U+FBAE are Urdu's own he and ye: a font can
    // have the Arabic letters and lack these, so one with all is asked for.
    let both = [(FontFamily::Proportional, false), (FontFamily::Monospace, false)];
    add("arabic", "sans-serif:charset=fedf fb8a fba6 fbae", &both);
    add("symbols", ":charset=23f5 2714", &both);
    add("cjk", ":lang=zh-cn", &both);
    ctx.set_fonts(fonts);
}
