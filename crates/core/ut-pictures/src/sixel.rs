//! Sixel: a picture as rows of characters, each standing for six pixels
//! above one another in one colour (`chafa`, `img2sixel`, `gnuplot`).

use crate::{Picture, MOST_PIXELS};

const WIDEST: usize = 8192;

/// Collects a Sixel picture byte by byte.
pub struct Decoder {
    /// Colour numbers per pixel, 0 for untouched, else number + 1.
    rows: Vec<Vec<u16>>,
    colors: Vec<[u8; 3]>,
    color: u16,
    x: usize,
    band: usize,
    width: usize,
    height: usize,
    /// The command being read and its numbers.
    command: u8,
    numbers: Vec<usize>,
    /// Pixels nothing was drawn on stay see-through.
    see_through: bool,
    total: usize,
}

impl Decoder {
    /// `background` is the second number of the opening sequence: 1 keeps
    /// what's behind.
    pub fn new(background: u16) -> Decoder {
        // The VT340's colours, in percent.
        let usual = [
            (0, 0, 0), (20, 20, 80), (80, 13, 13), (20, 80, 20), (80, 20, 80), (20, 80, 80), (80, 80, 20), (53, 53, 53),
            (26, 26, 26), (33, 33, 60), (60, 26, 26), (33, 60, 33), (60, 33, 60), (33, 60, 60), (60, 60, 33), (80, 80, 80),
        ];
        let mut colors: Vec<[u8; 3]> = usual.iter().map(|&(r, g, b)| [percent(r), percent(g), percent(b)]).collect();
        colors.resize(1024, [0; 3]);
        Decoder { rows: Vec::new(), colors, color: 0, x: 0, band: 0, width: 0, height: 0, command: 0, numbers: Vec::new(), see_through: background == 1, total: 0 }
    }

    pub fn put(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' if self.command != 0 => {
                let last = self.numbers.last_mut().expect("a command starts with one number");
                *last = (*last * 10 + usize::from(byte - b'0')).min(100_000);
            }
            b';' if self.command != 0 => {
                if self.numbers.len() < 8 {
                    self.numbers.push(0);
                }
            }
            b'#' | b'!' | b'"' => {
                self.finish_command();
                self.command = byte;
                self.numbers = vec![0];
            }
            b'?'..=b'~' => {
                let times = if self.command == b'!' { self.numbers[0].max(1) } else { 1 };
                if self.command == b'!' {
                    self.command = 0;
                } else {
                    self.finish_command();
                }
                self.draw(byte - b'?', times);
            }
            b'$' => {
                self.finish_command();
                self.x = 0;
            }
            b'-' => {
                self.finish_command();
                self.x = 0;
                self.band += 1;
            }
            _ => {}
        }
    }

    fn finish_command(&mut self) {
        let n = std::mem::take(&mut self.numbers);
        match std::mem::take(&mut self.command) {
            b'#' => {
                let number = n[0].min(self.colors.len() - 1);
                if n.len() >= 5 {
                    self.colors[number] = match n[1] {
                        1 => from_hls(n[2] % 360, n[3].min(100), n[4].min(100)),
                        _ => [percent(n[2]), percent(n[3]), percent(n[4])],
                    };
                }
                self.color = number as u16;
            }
            b'"' if n.len() >= 4 => {
                // The size it says it has. Pixels may go past it.
                if n[2] <= WIDEST && n[2].saturating_mul(n[3]) <= MOST_PIXELS {
                    (self.width, self.height) = (self.width.max(n[2]), self.height.max(n[3]));
                }
            }
            _ => {}
        }
    }

    fn draw(&mut self, bits: u8, times: usize) {
        let (from, to) = (self.x.min(WIDEST), (self.x + times).min(WIDEST));
        self.x = to;
        self.width = self.width.max(to);
        for bit in (0..6).filter(|b| bits & (1 << b) != 0) {
            let y = self.band * 6 + bit;
            if y >= WIDEST * 2 {
                return;
            }
            if self.rows.len() <= y {
                self.rows.resize(y + 1, Vec::new());
            }
            let row = &mut self.rows[y];
            if row.len() < to {
                if self.total + to - row.len() > MOST_PIXELS {
                    return;
                }
                self.total += to - row.len();
                row.resize(to, 0);
            }
            row[from..to].fill(self.color + 1);
        }
        self.height = self.height.max(self.band * 6 + if bits == 0 { 1 } else { 8 - bits.leading_zeros() as usize });
    }

    pub fn finish(mut self) -> Option<Picture> {
        self.finish_command();
        let (width, height) = (self.width, self.height);
        if width == 0 || height == 0 || width.checked_mul(height)? > MOST_PIXELS {
            return None;
        }
        let untouched = if self.see_through { [0; 4] } else { [self.colors[0][0], self.colors[0][1], self.colors[0][2], 255] };
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let row = self.rows.get(y).map(Vec::as_slice).unwrap_or_default();
            for x in 0..width {
                pixels.extend(match row.get(x) {
                    Some(0) | None => untouched,
                    Some(n) => {
                        let [r, g, b] = self.colors[usize::from(n - 1)];
                        [r, g, b, 255]
                    }
                });
            }
        }
        Picture::new(width as u32, height as u32, pixels)
    }
}

fn percent(v: usize) -> u8 {
    ((v.min(100) * 255 + 50) / 100) as u8
}

/// Hue (blue is 0, as on the VT340), lightness and saturation in percent.
fn from_hls(hue: usize, light: usize, saturation: usize) -> [u8; 3] {
    let (h, l, s) = ((hue as f32 + 240.0) % 360.0 / 60.0, light as f32 / 100.0, saturation as f32 / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r, g, b].map(|v| ((v + l - c / 2.0) * 255.0).round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(text: &str, background: u16) -> Option<Picture> {
        let mut d = Decoder::new(background);
        text.bytes().for_each(|b| d.put(b));
        d.finish()
    }

    fn at(p: &Picture, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width + x) * 4) as usize;
        p.pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn colours_repeats_and_new_rows() {
        // Three red columns, blue drawn over the middle of the next band.
        let p = decode("#1;2;100;0;0#2;2;0;0;100#1!3~-?#2@", 1).unwrap();
        assert_eq!((p.width, p.height), (3, 7));
        assert_eq!(at(&p, 2, 5), [255, 0, 0, 255]);
        assert_eq!(at(&p, 1, 6), [0, 0, 255, 255]);
        assert_eq!(at(&p, 0, 6), [0, 0, 0, 0]);
        assert_eq!(at(&decode("#1;2;100;0;0#1@-@", 0).unwrap(), 0, 3)[3], 255);
    }

    #[test]
    fn hue_lightness_saturation() {
        assert_eq!(from_hls(120, 50, 100), [255, 0, 0]);
        assert_eq!(from_hls(0, 50, 100), [0, 0, 255]);
        assert_eq!(from_hls(7, 100, 0), [255, 255, 255]);
    }

    #[test]
    fn nonsense_and_huge_sizes_are_survived() {
        assert_eq!(decode("", 0), None);
        assert_eq!(decode("\"1;1;99999;99999", 0), None);
        assert!(decode("!99999999999999~", 0).unwrap().width as usize <= WIDEST);
        decode("#;;;;;;;;;;;;;!;#9999;1;999;999;999~\"~$-", 1);
        decode(&"-".repeat(100_000), 0);
        let tall = format!("{}~", "-".repeat(50_000));
        decode(&tall, 0);
    }
}
