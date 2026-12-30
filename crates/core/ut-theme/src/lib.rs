//! `ut-theme`: what the terminal's colours are and where they come from.
//!
//! Pure data, no toolkit: a [`Theme`] is the sixteen terminal colours plus
//! the colours of the window around them. Three sources feed it:
//!
//! 1. the built-in list ([`builtin`]), whose first entry follows Zohara's
//!    own look;
//! 2. theme files the user drops in, in this crate's small `key = "#rrggbb"`
//!    format, or imported from Konsole or kitty ([`import`]);
//! 3. the desktop: [`desktop`] reads the accent and background people pick
//!    in Zohara Settings (`~/.config/zohara/theme.json`) and which side the
//!    window buttons are on, so this window matches the ones next to it.
//!
//! There are no dependencies on purpose: the parsing is a few lines, and it
//! keeps the crate usable from both front ends.

pub mod desktop;
pub mod import;

/// One opaque colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Parse `#rgb` or `#rrggbb` (the `#` is optional).
    pub fn parse(text: &str) -> Option<Rgb> {
        let h = text.trim().trim_start_matches('#');
        if !h.is_ascii() {
            return None;
        }
        match h.len() {
            3 => {
                let d = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|v| v * 17);
                Some(Rgb(d(0)?, d(1)?, d(2)?))
            }
            6 => {
                let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
                Some(Rgb(b(0)?, b(2)?, b(4)?))
            }
            _ => None,
        }
    }

    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// `self` moved `t` (0 to 1) of the way toward `other`.
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }

    /// Dark enough to need light text on top (the same rule Zohara Settings uses).
    pub fn is_dark(self) -> bool {
        0.299 * self.0 as f32 + 0.587 * self.1 as f32 + 0.114 * self.2 as f32 <= 140.0
    }

    fn channel(v: u8) -> f32 {
        let c = v as f32 / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    /// WCAG contrast ratio between two colours, 1 (same) to 21.
    pub fn contrast(self, other: Rgb) -> f32 {
        let l = |c: Rgb| 0.2126 * Self::channel(c.0) + 0.7152 * Self::channel(c.1) + 0.0722 * Self::channel(c.2);
        let (a, b) = (l(self), l(other));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

/// Every colour the terminal and its window use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Stable name for the settings file.
    pub id: String,
    pub name: String,
    /// The text area.
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    /// The title bar and side sheet.
    pub window: Rgb,
    pub window_text: Rgb,
    pub accent: Rgb,
    /// Black, red, green, yellow, blue, magenta, cyan, white, then the bright eight.
    pub ansi: [Rgb; 16],
}

const fn c(v: u32) -> Rgb {
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    #[allow(clippy::too_many_arguments)]
    fn make(id: &str, name: &str, bg: u32, fg: u32, cursor: u32, selection: u32, window: u32, window_text: u32, accent: u32, ansi: [u32; 16]) -> Theme {
        Theme {
            id: id.into(),
            name: name.into(),
            background: c(bg),
            foreground: c(fg),
            cursor: c(cursor),
            selection: c(selection),
            window: c(window),
            window_text: c(window_text),
            accent: c(accent),
            ansi: ansi.map(c),
        }
    }

    pub fn is_dark(&self) -> bool {
        self.window.is_dark()
    }

    /// Secondary text on the window: readable, but quieter.
    pub fn muted(&self) -> Rgb {
        self.window_text.mix(self.window, 0.27)
    }

    /// A raised surface on the window (a hovered row, a field).
    pub fn raised(&self) -> Rgb {
        self.window.mix(self.window_text, 0.08)
    }

    /// Hairlines between surfaces.
    pub fn line(&self) -> Rgb {
        self.window.mix(self.window_text, 0.14)
    }

    /// Red that stays readable on the window.
    pub fn danger(&self) -> Rgb {
        if self.is_dark() { c(0xff7b72) } else { c(0xb3261e) }
    }

    /// Amber that stays readable on the window.
    pub fn warning(&self) -> Rgb {
        if self.is_dark() { c(0xe8b44c) } else { c(0x8a5a00) }
    }

    /// Green that stays readable on the window.
    pub fn good(&self) -> Rgb {
        if self.is_dark() { c(0x6cc47a) } else { c(0x1f7a35) }
    }

    /// Write the theme in the format [`Theme::from_text`] reads.
    pub fn to_text(&self) -> String {
        let mut out = format!("name = \"{}\"\n", self.name.replace(['"', '\n'], " "));
        for (key, value) in [
            ("background", self.background),
            ("foreground", self.foreground),
            ("cursor", self.cursor),
            ("selection", self.selection),
            ("window", self.window),
            ("window_text", self.window_text),
            ("accent", self.accent),
        ] {
            out.push_str(&format!("{key} = \"{}\"\n", value.hex()));
        }
        for (i, colour) in self.ansi.iter().enumerate() {
            out.push_str(&format!("color{i} = \"{}\"\n", colour.hex()));
        }
        out
    }

    /// Read a theme file: `key = "#rrggbb"` lines. Anything missing is
    /// filled in from the background and foreground, so a file with only
    /// those two and a few colours still gives a whole theme.
    pub fn from_text(id: &str, text: &str) -> Result<Theme, String> {
        let mut found: Vec<(String, String)> = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            found.push((key.trim().to_ascii_lowercase(), value.trim().trim_matches('"').to_string()));
        }
        Self::from_pairs(id, &found)
    }

    pub(crate) fn from_pairs(id: &str, pairs: &[(String, String)]) -> Result<Theme, String> {
        let raw = |key: &str| pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let colour = |key: &str| -> Result<Option<Rgb>, String> {
            match raw(key) {
                None => Ok(None),
                Some(v) => Rgb::parse(v).map(Some).ok_or_else(|| format!("{key}: \"{v}\" is not a colour like #1a2b3c")),
            }
        };
        let background = colour("background")?.ok_or("the file has no background colour")?;
        let foreground = colour("foreground")?.ok_or("the file has no foreground colour")?;
        let mut theme = if background.is_dark() { zohara_dark() } else { zohara_light() };
        theme.id = id.to_string();
        theme.name = raw("name").filter(|n| !n.is_empty()).unwrap_or(id).to_string();
        theme.background = background;
        theme.foreground = foreground;
        theme.cursor = colour("cursor")?.unwrap_or(foreground);
        theme.accent = colour("accent")?.unwrap_or(theme.accent);
        theme.selection = colour("selection")?.unwrap_or(background.mix(theme.accent, 0.42));
        theme.window = colour("window")?.unwrap_or(background.mix(foreground, 0.04));
        theme.window_text = colour("window_text")?.unwrap_or(foreground);
        for (i, slot) in theme.ansi.iter_mut().enumerate() {
            if let Some(v) = colour(&format!("color{i}"))? {
                *slot = v;
            }
        }
        Ok(theme)
    }
}

/// Zohara's own dark look: the background and accent Zohara Settings ships with.
pub fn zohara_dark() -> Theme {
    Theme::make(
        "zohara-dark", "Zohara Dark", 0x141417, 0xe4e4e7, 0xf4f4f5, 0x2f4f86, 0x1a1a1e, 0xffffff, 0x4c8dff,
        [
            0x2a2a30, 0xe5484d, 0x5bb06b, 0xd9a13b, 0x5a93f5, 0xb57edc, 0x45aeb5, 0xc9c9cf,
            0x74747e, 0xff7b72, 0x7fd08d, 0xf0c266, 0x86b1ff, 0xcfa2ee, 0x70cdd3, 0xf7f7f8,
        ],
    )
}

pub fn zohara_light() -> Theme {
    Theme::make(
        "zohara-light", "Zohara Light", 0xfcfcfd, 0x26262b, 0x16161a, 0xbcd3ff, 0xf3f3f6, 0x16161a, 0x2f6fe0,
        [
            0x26262b, 0xb3261e, 0x1f7a35, 0x8a5a00, 0x1f5fcc, 0x8339a8, 0x0f6f78, 0x6d6d76,
            0x55555e, 0xc7362d, 0x2a8a43, 0x9a6800, 0x3572dd, 0x9549ba, 0x1b7f89, 0x4a4a52,
        ],
    )
}

/// The themes that come with the app, the default first.
pub fn builtin() -> Vec<Theme> {
    vec![
        zohara_dark(),
        zohara_light(),
        Theme::make(
            "ink", "Ink", 0x0b0f14, 0xc8d3df, 0xffb454, 0x274364, 0x10161d, 0xdde6ef, 0xffb454,
            [
                0x1d2630, 0xf07178, 0x9ccc65, 0xffb454, 0x59a8e8, 0xc792ea, 0x5ccfc0, 0xc8d3df,
                0x5c6b7a, 0xff8f96, 0xb9e08a, 0xffd173, 0x82c1f5, 0xdbb2f5, 0x8ae6da, 0xf2f6fa,
            ],
        ),
        Theme::make(
            "clay", "Clay", 0x211c1a, 0xe9ddd3, 0xe08e5b, 0x57402f, 0x2a2421, 0xf2e8e0, 0xe08e5b,
            [
                0x3a322e, 0xd9604f, 0x9aa95b, 0xd9a552, 0x7f9fb5, 0xb98aa0, 0x82a99a, 0xd8c9bd,
                0x85766c, 0xec8372, 0xb6c47a, 0xedc27a, 0xa0bccf, 0xd0a8bb, 0xa3c5b8, 0xfaf3ec,
            ],
        ),
        Theme::make(
            "paper", "Paper", 0xf7f2e7, 0x3b362c, 0x7a4b2a, 0xe3d3ae, 0xeee7d7, 0x2e2a22, 0x8c4a1f,
            [
                0x3b362c, 0xa3341f, 0x55700f, 0x8a5d00, 0x2b5f8c, 0x80407a, 0x2b6e66, 0x7a7262,
                0x625b4d, 0xb5432d, 0x66811a, 0x996a08, 0x3a6f9d, 0x91508b, 0x397d75, 0x4d473b,
            ],
        ),
        Theme::make(
            "contrast-dark", "High Contrast Dark", 0x000000, 0xffffff, 0xffff00, 0x0050b3, 0x000000, 0xffffff, 0xffd60a,
            [
                0x000000, 0xff6b6b, 0x5dff7a, 0xffff4d, 0x7db8ff, 0xff9bff, 0x5cf5ff, 0xffffff,
                0xb8b8b8, 0xff9999, 0x9affab, 0xffff99, 0xadd3ff, 0xffc2ff, 0xa3faff, 0xffffff,
            ],
        ),
        Theme::make(
            "contrast-light", "High Contrast Light", 0xffffff, 0x000000, 0x000000, 0xffe066, 0xffffff, 0x000000, 0x0039a6,
            [
                0x000000, 0x9b0000, 0x005c12, 0x5c4400, 0x00329b, 0x6b0080, 0x00525c, 0x3d3d3d,
                0x2b2b2b, 0xa80000, 0x00640f, 0x664b00, 0x0039a6, 0x74008a, 0x005a66, 0x1f1f1f,
            ],
        ),
        // Okabe and Ito's colours, which people with the common kinds of
        // colour blindness can tell apart: red and green become vermilion
        // and a blue-leaning green of clearly different brightness.
        Theme::make(
            "colour-safe", "Colour-blind Safe", 0x16181c, 0xeceff3, 0xf0e442, 0x23507a, 0x1c1f24, 0xf4f6f8, 0x56b4e9,
            [
                0x2c3037, 0xe0702a, 0x009e73, 0xe69f00, 0x3d95cf, 0xcc79a7, 0x56b4e9, 0xd3d8df,
                0x7f8792, 0xff935a, 0x3cc9a0, 0xf0e442, 0x7cc4ee, 0xe3a3c6, 0x93d2f5, 0xffffff,
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_and_print() {
        assert_eq!(Rgb::parse("#4c8dff"), Some(Rgb(0x4c, 0x8d, 0xff)));
        assert_eq!(Rgb::parse("fff"), Some(Rgb(255, 255, 255)));
        assert_eq!(Rgb::parse("blue"), None);
        assert_eq!(Rgb::parse("#ééé"), None);
        assert_eq!(Rgb(1, 2, 255).hex(), "#0102ff");
    }

    #[test]
    fn a_theme_survives_being_written_and_read() {
        for theme in builtin() {
            assert_eq!(Theme::from_text(&theme.id, &theme.to_text()).unwrap(), theme);
        }
    }

    #[test]
    fn a_short_file_still_gives_a_whole_theme() {
        let t = Theme::from_text("mine", "background = \"#101010\"\nforeground = \"#eeeeee\"\ncolor1 = \"#ff0000\"\n").unwrap();
        assert_eq!(t.name, "mine");
        assert_eq!(t.ansi[1], Rgb(255, 0, 0));
        assert_eq!(t.ansi[2], zohara_dark().ansi[2]);
        assert!(t.is_dark());
    }

    #[test]
    fn bad_files_say_what_is_wrong() {
        assert!(Theme::from_text("x", "foreground = \"#fff\"").unwrap_err().contains("background"));
        assert!(Theme::from_text("x", "background = \"#000\"\nforeground = \"white\"").unwrap_err().contains("white"));
    }

    /// Text has to be readable in every theme: 4.5 is WCAG AA, 7 is AAA.
    #[test]
    fn every_theme_is_readable() {
        for t in builtin() {
            let need = if t.id.starts_with("contrast") { 7.0 } else { 4.5 };
            assert!(t.foreground.contrast(t.background) >= need, "{} text", t.id);
            assert!(t.window_text.contrast(t.window) >= need, "{} window text", t.id);
            assert!(t.muted().contrast(t.window) >= 4.5, "{} muted text {}", t.id, t.muted().contrast(t.window));
            assert!(t.foreground.contrast(t.selection) >= 4.5, "{} selected text {}", t.id, t.foreground.contrast(t.selection));
            for i in [1usize, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14] {
                let ratio = t.ansi[i].contrast(t.background);
                let need = if t.id.starts_with("contrast") { 7.0 } else { 3.9 };
                assert!(ratio >= need, "{} colour {i} has contrast {ratio}", t.id);
            }
        }
    }

    #[test]
    fn theme_ids_are_unique() {
        let mut ids: Vec<String> = builtin().into_iter().map(|t| t.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), builtin().len());
    }
}
