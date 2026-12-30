//! `ut-bidi`: showing Urdu, Arabic and other right-to-left text in a grid
//! of cells.
//!
//! A terminal stores text in the order it was written. Two things have to
//! happen before right-to-left text can be read on screen:
//!
//! - **Order.** [`visual_order`] works out which cell goes where. It is the
//!   Unicode bidirectional algorithm cut down to what a terminal line
//!   needs: strong left and right letters, numbers, neutrals between them
//!   and mirrored brackets; no explicit embedding codes. The line's base
//!   direction is always left to right, because prompts, tables and code
//!   depend on their left edge staying put.
//! - **Joining.** Arabic script letters change shape with their
//!   neighbours. [`shape`] picks the joined form from Unicode's
//!   presentation forms, one letter per cell, so columns stay aligned.
//!   (Font shaping engines do this better, but give up the grid.)
//!
//! Nothing here changes the stored text: selection, copying and search keep
//! working on what the program wrote.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    L,
    R,
    Number,
    Neutral,
}

/// Is this a right-to-left letter?
pub fn is_rtl(c: char) -> bool {
    matches!(c as u32,
        0x0590..=0x05FF | 0x0600..=0x0605 | 0x0608 | 0x060B | 0x060D | 0x061B..=0x064A | 0x066D..=0x066F
        | 0x0671..=0x06D5 | 0x06E5..=0x06E6 | 0x06EE..=0x06EF | 0x06FA..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF
        | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// Quick test, so ordinary lines cost nothing.
pub fn has_rtl(text: &str) -> bool {
    text.chars().any(is_rtl)
}

fn class(c: char) -> Class {
    if is_rtl(c) {
        Class::R
    } else if c.is_ascii_digit() || matches!(c as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9) {
        Class::Number
    } else if c.is_alphabetic() {
        Class::L
    } else {
        Class::Neutral
    }
}

/// The order to draw a line's cells in: `result[visual position]` is the
/// index of the cell to draw there. `cells` holds each cell's text; an
/// empty one is the second half of a wide character and stays with it.
pub fn visual_order(cells: &[&str]) -> Vec<usize> {
    order_with_base(cells, false)
}

fn order_with_base(cells: &[&str], rtl_base: bool) -> Vec<usize> {
    let n = cells.len();
    let identity: Vec<usize> = (0..n).collect();
    let mut classes: Vec<Class> = cells.iter().map(|t| t.chars().next().map(class).unwrap_or(Class::Neutral)).collect();
    if !rtl_base && !classes.contains(&Class::R) {
        return identity;
    }
    for i in 1..n {
        if cells[i].is_empty() {
            classes[i] = classes[i - 1];
        }
    }

    // A separator between two digits belongs to the number (12:30, 3.14).
    for i in 1..n.saturating_sub(1) {
        if matches!(cells[i], "." | "," | ":" | "/" | "-") && classes[i - 1] == Class::Number && classes[i + 1] == Class::Number {
            classes[i] = Class::Number;
        }
    }

    // Levels: 0 left to right, 1 right to left, 2 a number inside
    // right-to-left text.
    let mut levels = vec![0u8; n];
    let mut last_strong = if rtl_base { Class::R } else { Class::L };
    let left = if rtl_base { 2 } else { 0 };
    for i in 0..n {
        match classes[i] {
            Class::L => {
                last_strong = Class::L;
                levels[i] = left;
            }
            Class::R => {
                last_strong = Class::R;
                levels[i] = 1;
            }
            Class::Number => levels[i] = if last_strong == Class::R { 2 } else { left },
            Class::Neutral => {}
        }
    }
    // Neutrals take the direction of what's on both sides, else the line's.
    let mut i = 0;
    while i < n {
        if classes[i] != Class::Neutral {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && classes[i] == Class::Neutral {
            i += 1;
        }
        let level = |i: usize| if classes[i] == Class::L { left } else { 1 };
        let base = u8::from(rtl_base);
        let before = if start > 0 { level(start - 1) } else { base };
        let after = if i < n { level(i) } else { base };
        levels[start..i].fill(if before == after { before } else { base });
    }

    // Reverse from the highest level down (rule L2).
    let mut order = identity;
    for level in [2u8, 1] {
        let mut i = 0;
        while i < n {
            if levels[order[i]] < level {
                i += 1;
                continue;
            }
            let start = i;
            while i < n && levels[order[i]] >= level {
                i += 1;
            }
            order[start..i].reverse();
        }
    }
    // Reversing put the halves of wide characters the wrong way round.
    for i in 1..n {
        if order[i - 1] == order[i] + 1 && cells[order[i - 1]].is_empty() && !cells[order[i]].is_empty() {
            order.swap(i - 1, i);
        }
    }
    order
}

/// How a letter joins its neighbours, with its four shapes: isolated,
/// final, initial, medial. Letters that only join backwards have 0 for the
/// last two.
fn forms(c: char) -> Option<[u32; 4]> {
    let four = |a: u32| [a, a + 1, a + 2, a + 3];
    let two = |a: u32| [a, a + 1, 0, 0];
    Some(match c as u32 {
        0x0621 => [0xFE80, 0, 0, 0],
        0x0622 => two(0xFE81),
        0x0623 => two(0xFE83),
        0x0624 => two(0xFE85),
        0x0625 => two(0xFE87),
        0x0626 => four(0xFE89),
        0x0627 => two(0xFE8D),
        0x0628 => four(0xFE8F),
        0x0629 => two(0xFE93),
        0x062A => four(0xFE95),
        0x062B => four(0xFE99),
        0x062C => four(0xFE9D),
        0x062D => four(0xFEA1),
        0x062E => four(0xFEA5),
        0x062F => two(0xFEA9),
        0x0630 => two(0xFEAB),
        0x0631 => two(0xFEAD),
        0x0632 => two(0xFEAF),
        0x0633 => four(0xFEB1),
        0x0634 => four(0xFEB5),
        0x0635 => four(0xFEB9),
        0x0636 => four(0xFEBD),
        0x0637 => four(0xFEC1),
        0x0638 => four(0xFEC5),
        0x0639 => four(0xFEC9),
        0x063A => four(0xFECD),
        0x0640 => [0x0640; 4],
        0x0641 => four(0xFED1),
        0x0642 => four(0xFED5),
        0x0643 => four(0xFED9),
        0x0644 => four(0xFEDD),
        0x0645 => four(0xFEE1),
        0x0646 => four(0xFEE5),
        0x0647 => four(0xFEE9),
        0x0648 => two(0xFEED),
        0x0649 => two(0xFEEF),
        0x064A => four(0xFEF1),
        // Letters Urdu and Persian add.
        0x0679 => four(0xFB66),
        0x067E => four(0xFB56),
        0x0686 => four(0xFB7A),
        0x0688 => two(0xFB88),
        0x0691 => two(0xFB8C),
        0x0698 => two(0xFB8A),
        0x06A9 => four(0xFB8E),
        0x06AF => four(0xFB92),
        0x06BA => two(0xFB9E),
        0x06BE => four(0xFBAA),
        0x06C0 => two(0xFBA4),
        0x06C1 => four(0xFBA6),
        0x06CC => four(0xFBFC),
        0x06D2 => two(0xFBAE),
        0x06D3 => two(0xFBB0),
        _ => return None,
    })
}

/// The mirror image of a bracket, for right-to-left runs.
fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        other => other,
    }
}

/// Each cell's text with its letter in the shape it takes next to its
/// neighbours, in stored order. Marks after the letter are kept.
pub fn shape(cells: &[&str]) -> Vec<String> {
    let first = |i: usize| cells.get(i).and_then(|t| t.chars().next());
    // ہ and گ and the rest join on both sides; ا د ر و only to the one before.
    let joins_next = |i: usize| first(i).and_then(forms).is_some_and(|f| f[2] != 0);
    let joins_prev = |i: usize| first(i).and_then(forms).is_some_and(|f| f[1] != 0);
    (0..cells.len())
        .map(|i| {
            let Some(c) = first(i) else { return String::new() };
            let Some(f) = forms(c) else { return cells[i].to_string() };
            let prev = i > 0 && joins_next(i - 1) && f[1] != 0;
            let next = f[2] != 0 && i + 1 < cells.len() && joins_prev(i + 1);
            let code = match (prev, next) {
                (false, false) => f[0],
                (true, false) => f[1],
                (false, true) => f[2],
                (true, true) => f[3],
            };
            let mut out = String::new();
            out.push(char::from_u32(code).unwrap_or(c));
            out.extend(cells[i].chars().skip(1));
            out
        })
        .collect()
}

/// Lay out one line: the text to draw in each column, and for each column
/// the index of the stored cell it came from.
pub fn layout(cells: &[&str]) -> (Vec<String>, Vec<usize>) {
    let order = visual_order(cells);
    let shaped = shape(cells);
    // A bracket is mirrored when it was reversed with the text around it.
    let reversed = |v: usize| {
        let i = order[v];
        (v > 0 && order[v - 1] == i + 1) || (v + 1 < order.len() && order[v + 1] + 1 == i)
    };
    let text = (0..order.len())
        .map(|v| {
            let t = &shaped[order[v]];
            match t.chars().next() {
                Some(c) if mirror(c) != c && reversed(v) => mirror(c).to_string(),
                _ => t.clone(),
            }
        })
        .collect();
    (text, order)
}

/// Lay out a plain string (interface text rather than terminal cells) for
/// a toolkit that draws left to right and doesn't join letters itself.
/// `rtl` says the sentence as a whole reads right to left.
pub fn display(text: &str, rtl: bool) -> String {
    if !has_rtl(text) {
        return text.to_string();
    }
    text.lines()
        .map(|line| {
            let mut cells: Vec<String> = Vec::new();
            for c in line.chars() {
                let mark = matches!(c as u32, 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4);
                match cells.last_mut() {
                    Some(last) if mark => last.push(c),
                    _ => cells.push(c.to_string()),
                }
            }
            if !rtl {
                let refs: Vec<&str> = cells.iter().map(String::as_str).collect();
                return layout(&refs).0.concat();
            }
            let refs: Vec<&str> = cells.iter().map(String::as_str).collect();
            let shaped = shape(&refs);
            order_with_base(&refs, true)
                .iter()
                .map(|&i| shaped[i].chars().next().map(mirror).filter(|m| !shaped[i].starts_with(*m)).map(String::from).unwrap_or_else(|| shaped[i].clone()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(text: &str) -> Vec<String> {
        text.chars().map(|c| c.to_string()).collect()
    }

    fn drawn(text: &str) -> String {
        let c = cells(text);
        let refs: Vec<&str> = c.iter().map(String::as_str).collect();
        visual_order(&refs).into_iter().map(|i| refs[i]).collect()
    }

    #[test]
    fn plain_lines_are_untouched() {
        assert_eq!(drawn("ls -la /etc (x)"), "ls -la /etc (x)");
        assert!(!has_rtl("cargo build"));
    }

    #[test]
    fn a_word_is_reversed_and_the_prompt_stays() {
        assert_eq!(drawn("$ echo \u{0633}\u{0644}\u{0627}\u{0645} ok"), "$ echo \u{0645}\u{0627}\u{0644}\u{0633} ok");
    }

    #[test]
    fn two_words_reverse_together() {
        // Hebrew letters: no joining to worry about.
        assert_eq!(drawn("a \u{5d0}\u{5d1} \u{5d2}\u{5d3} b"), "a \u{5d3}\u{5d2} \u{5d1}\u{5d0} b");
    }

    #[test]
    fn numbers_keep_their_digits_in_order() {
        assert_eq!(drawn("\u{5d0} 12:30 \u{5d1}"), "\u{5d1} 12:30 \u{5d0}");
    }

    #[test]
    fn letters_join() {
        let c = cells("\u{0633}\u{0644}\u{0627}\u{0645}");
        let refs: Vec<&str> = c.iter().map(String::as_str).collect();
        // seen initial, lam medial, alef final, meem isolated (alef doesn't join on)
        assert_eq!(shape(&refs).concat(), "\u{FEB3}\u{FEE0}\u{FE8E}\u{FEE1}");
    }

    #[test]
    fn urdu_letters_join() {
        // پاکستان
        let c = cells("\u{067E}\u{0627}\u{06A9}\u{0633}\u{062A}\u{0627}\u{0646}");
        let refs: Vec<&str> = c.iter().map(String::as_str).collect();
        assert_eq!(shape(&refs).concat(), "\u{FB58}\u{FE8E}\u{FB90}\u{FEB4}\u{FE98}\u{FE8E}\u{FEE5}");
    }

    #[test]
    fn vowel_marks_stay_on_their_letter() {
        let refs = ["\u{0628}\u{064E}", "\u{0628}"];
        assert_eq!(shape(&refs)[0], "\u{FE91}\u{064E}");
    }

    #[test]
    fn brackets_inside_right_to_left_text_are_mirrored() {
        let c = cells("\u{5d0}(\u{5d1})\u{5d2}");
        let refs: Vec<&str> = c.iter().map(String::as_str).collect();
        assert_eq!(layout(&refs).0.concat(), "\u{5d2}(\u{5d1})\u{5d0}");
    }

    #[test]
    fn wide_characters_keep_their_halves_in_order() {
        let refs = ["\u{5d0}", "中", "", "\u{5d1}"];
        let order = visual_order(&refs);
        let at = order.iter().position(|&i| i == 1).unwrap();
        assert_eq!(order[at + 1], 2);
    }

    #[test]
    fn an_interface_sentence_ends_on_the_left() {
        let shown = display("\u{5d0}\u{5d1} Tab.", true);
        assert_eq!(shown, ".Tab \u{5d1}\u{5d0}");
        assert_eq!(display("Settings", true), "Settings");
    }
}
