//! The kitty graphics protocol: `ESC _ G key=value,... ; base64 ESC \`.
//! <https://sw.kovidgoyal.net/kitty/graphics-protocol/>
//!
//! Supported: pixels and PNG sent in the text itself, in pieces and
//! compressed; showing, cropping, scaling to cells, and deleting. Not
//! supported, and answered with an error where the program asks: pictures
//! named by a file on this computer (a program at the other end of an SSH
//! connection has no business naming those), animation, and pictures tied
//! to placeholder characters.

use crate::{Picture, MOST_PIXELS};

/// One command, as sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Command {
    /// `t` send, `T` send and show, `p` show, `d` delete, `q` ask, …
    pub action: char,
    pub id: u32,
    /// A number of the program's own, answered with the id it got.
    pub number: u32,
    pub placement: u32,
    /// 1: keep successes to yourself. 2: errors too.
    pub quiet: u32,
    pub more: bool,
    /// `d` for in the text itself, else a file of some kind.
    pub medium: char,
    pub format: u32,
    pub compressed: bool,
    pub width: u32,
    pub height: u32,
    /// The part to show, and into how many cells.
    pub source: (u32, u32, u32, u32),
    pub columns: u32,
    pub rows: u32,
    pub keep_cursor: bool,
    pub placeholders: bool,
    pub delete: char,
    pub payload: Vec<u8>,
}

impl Command {
    /// Read what's between `ESC _` and `ESC \`. `None` if it isn't a
    /// graphics command.
    pub fn parse(data: &[u8]) -> Option<Command> {
        let data = data.strip_prefix(b"G")?;
        let split = data.iter().position(|b| *b == b';').unwrap_or(data.len());
        let mut c = Command { action: 't', medium: 'd', format: 32, delete: 'a', ..Default::default() };
        for pair in std::str::from_utf8(&data[..split]).ok()?.split(',') {
            let Some((key, value)) = pair.split_once('=') else { continue };
            let letter = value.chars().next().unwrap_or(' ');
            let number = value.parse::<u32>().unwrap_or(0);
            match key {
                "a" => c.action = letter,
                "i" => c.id = number,
                "I" => c.number = number,
                "p" => c.placement = number,
                "q" => c.quiet = number,
                "m" => c.more = number == 1,
                "t" => c.medium = letter,
                "f" => c.format = number,
                "o" => c.compressed = letter == 'z',
                "s" => c.width = number,
                "v" => c.height = number,
                "x" => c.source.0 = number,
                "y" => c.source.1 = number,
                "w" => c.source.2 = number,
                "h" => c.source.3 = number,
                "c" => c.columns = number,
                "r" => c.rows = number,
                "C" => c.keep_cursor = number == 1,
                "U" => c.placeholders = number == 1,
                "d" => c.delete = letter,
                _ => {}
            }
        }
        c.payload = data.get(split + 1..).unwrap_or_default().to_vec();
        Some(c)
    }

    /// The picture in the payload, once it's whole and out of base64.
    pub fn picture(&self, data: Vec<u8>) -> Result<Picture, &'static str> {
        if self.medium != 'd' {
            return Err("EINVAL:only pictures sent directly are accepted");
        }
        let data = if self.compressed { miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, MOST_PIXELS * 4).map_err(|_| "EINVAL:broken data")? } else { data };
        match self.format {
            100 => Picture::from_png(&data),
            24 => Picture::from_rgb(self.width, self.height, &data),
            32 => Picture::new(self.width, self.height, data),
            _ => return Err("EINVAL:unknown format"),
        }
        .ok_or("EINVAL:broken picture or wrong size")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_keys_and_payload() {
        let c = Command::parse(b"Ga=T,f=24,s=1,v=2,c=3,q=2,m=1,C=1;QUJD").unwrap();
        assert_eq!((c.action, c.format, c.width, c.height, c.columns, c.quiet, c.more, c.keep_cursor), ('T', 24, 1, 2, 3, 2, true, true));
        assert_eq!(c.payload, b"QUJD");
        assert_eq!(Command::parse(b"Xa=T"), None);
        assert!(Command::parse(b"G").is_some() && Command::parse(b"Ga=,=,,s=-1;").is_some());
    }

    #[test]
    fn pictures_in_every_format() {
        let c = |f: &str| Command::parse(f.as_bytes()).unwrap();
        assert_eq!(c("Gf=24,s=1,v=1").picture(vec![1, 2, 3]).unwrap().pixels, [1, 2, 3, 255]);
        assert_eq!(c("Gf=32,s=1,v=1").picture(vec![1, 2, 3, 4]).unwrap().pixels, [1, 2, 3, 4]);
        assert!(c("Gf=32,s=9,v=9").picture(vec![1, 2, 3, 4]).is_err());
        assert!(c("Gf=32,s=4294967295,v=4294967295").picture(vec![1]).is_err());
        assert!(c("Gt=f").picture(b"/etc/passwd".to_vec()).is_err());
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&[9, 8, 7, 6], 6);
        assert_eq!(c("Gf=32,s=1,v=1,o=z").picture(packed).unwrap().pixels, [9, 8, 7, 6]);

        let mut file = Vec::new();
        let mut e = png::Encoder::new(&mut file, 2, 1);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&[255, 0, 0, 0, 255, 0]).unwrap();
        assert_eq!(c("Gf=100").picture(file.clone()).unwrap().pixels, [255, 0, 0, 255, 0, 255, 0, 255]);
        file.truncate(40);
        assert!(c("Gf=100").picture(file).is_err());
    }
}
