//! Reading colour schemes made for other terminals.
//!
//! Konsole's `.colorscheme` files (Zohara ships with Konsole, so this is
//! what people already have) and kitty's `.conf` themes. Both are turned
//! into the same key and value pairs [`Theme::from_text`] understands.

use crate::{Rgb, Theme};

/// Read a theme file of any supported kind, telling them apart by content.
pub fn import(id: &str, text: &str) -> Result<Theme, String> {
    if text.contains("[Background]") && text.contains("Color=") {
        konsole(id, text)
    } else if text.lines().any(|l| !l.contains('=') && (l.trim_start().starts_with("color0 ") || l.trim_start().starts_with("background "))) {
        kitty(id, text)
    } else {
        Theme::from_text(id, text)
    }
}

fn konsole(id: &str, text: &str) -> Result<Theme, String> {
    let mut pairs = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
        } else if let Some(value) = line.strip_prefix("Color=") {
            let parts: Vec<u8> = value.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            let colour = match parts[..] {
                [r, g, b, ..] => Rgb(r, g, b),
                _ => Rgb::parse(value).ok_or_else(|| format!("[{section}] has an unreadable colour: {value}"))?,
            };
            let key = match section.as_str() {
                "Background" => "background".to_string(),
                "Foreground" => "foreground".to_string(),
                s => match s.strip_prefix("Color") {
                    // "Color3Intense" is the bright one of colour 3; "Color3Faint" has no place here.
                    Some(rest) => match (rest.strip_suffix("Intense"), rest.parse::<usize>()) {
                        (Some(n), _) => match n.parse::<usize>() {
                            Ok(n) if n < 8 => format!("color{}", n + 8),
                            _ => continue,
                        },
                        (None, Ok(n)) if n < 8 => format!("color{n}"),
                        _ => continue,
                    },
                    None => continue,
                },
            };
            pairs.push((key, colour.hex()));
        } else if let Some(name) = line.strip_prefix("Description=") {
            pairs.push(("name".to_string(), name.to_string()));
        }
    }
    Theme::from_pairs(id, &pairs)
}

fn kitty(id: &str, text: &str) -> Result<Theme, String> {
    let mut pairs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("## name:") {
            pairs.push(("name".to_string(), name.trim().to_string()));
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let (Some(key), Some(value)) = (words.next(), words.next()) else { continue };
        let key = match key {
            "selection_background" => "selection",
            k if k == "background" || k == "foreground" || k == "cursor" || k.starts_with("color") => k,
            _ => continue,
        };
        if value.starts_with('#') {
            pairs.push((key.to_string(), value.to_string()));
        }
    }
    Theme::from_pairs(id, &pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_konsole_scheme() {
        let text = "[Background]\nColor=35,38,39\n\n[BackgroundIntense]\nColor=61,56,70\n\n[Color1]\nColor=237,21,21\n\n[Color1Faint]\nColor=1,1,1\n\n[Color1Intense]\nColor=192,57,43\n\n[Foreground]\nColor=252,252,252\n\n[General]\nDescription=Breeze\n";
        let t = import("breeze", text).unwrap();
        assert_eq!(t.name, "Breeze");
        assert_eq!(t.background, Rgb(35, 38, 39));
        assert_eq!(t.ansi[1], Rgb(237, 21, 21));
        assert_eq!(t.ansi[9], Rgb(192, 57, 43));
    }

    #[test]
    fn reads_a_kitty_theme() {
        let text = "## name: Night\nbackground #1a1b26\nforeground #c0caf5\nselection_background #33467c\ncursor none\ncolor4 #7aa2f7\n";
        let t = import("night", text).unwrap();
        assert_eq!(t.name, "Night");
        assert_eq!(t.selection, Rgb(0x33, 0x46, 0x7c));
        assert_eq!(t.ansi[4], Rgb(0x7a, 0xa2, 0xf7));
    }

    #[test]
    fn reads_its_own_format() {
        let own = crate::zohara_light();
        assert_eq!(import("zohara-light", &own.to_text()).unwrap(), own);
    }
}
