//! `ut-pictures`: the two ways programs send pictures to a terminal,
//! [`sixel`] and [`kitty`], decoded to plain pixels.
//!
//! What arrives can come from anywhere (`cat` of a strange file, a remote
//! computer), so every size is checked before memory is set aside, and a
//! broken picture is dropped, never an error for the terminal.

pub mod kitty;
pub mod sixel;

/// The largest picture accepted, in pixels: 64 MB once decoded.
pub const MOST_PIXELS: usize = 16 * 1024 * 1024;

/// A picture: `width * height` pixels of red, green, blue and opacity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Picture {
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Picture> {
        let count = (width as usize).checked_mul(height as usize)?;
        (count > 0 && count <= MOST_PIXELS && pixels.len() == count * 4).then_some(Picture { width, height, pixels })
    }

    pub fn bytes(&self) -> usize {
        self.pixels.len()
    }

    /// Read a PNG file's content.
    pub fn from_png(data: &[u8]) -> Option<Picture> {
        let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(data), png::Limits { bytes: MOST_PIXELS * 8 });
        decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
        let mut reader = decoder.read_info().ok()?;
        let (width, height) = (reader.info().width, reader.info().height);
        if (width as usize).checked_mul(height as usize)? > MOST_PIXELS {
            return None;
        }
        let mut data = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut data).ok()?;
        data.truncate(frame.buffer_size());
        let pixels = match frame.color_type {
            png::ColorType::Rgba => data,
            png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
            _ => return None,
        };
        Picture::new(width, height, pixels)
    }

    /// Read rows of red, green, blue.
    pub fn from_rgb(width: u32, height: u32, data: &[u8]) -> Option<Picture> {
        Picture::new(width, height, data.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect())
    }
}
