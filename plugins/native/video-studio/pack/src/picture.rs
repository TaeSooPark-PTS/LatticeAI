//! Pictures in memory.

use lattice_pack_sdk::{PackError, PackResult};

/// Width and height of the small gray pictures that scenes are found with.
pub const SMALL: (usize, usize) = (64, 36);

/// Largest side that is decoded.
pub const MAX_SIDE: usize = 8_192;

/// Red, green and blue, eight bits each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Picture {
    pub fn png(&self) -> PackResult<Vec<u8>> {
        let bad = |error: png::EncodingError| PackError::internal(format!("PNG: {error}"));
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(bad)?;
        writer.write_image_data(&self.data).map_err(bad)?;
        writer.finish().map_err(bad)?;
        Ok(file)
    }
}

/// Size of a picture that is at most `most` wide and keeps its shape.
pub fn fitted(width: usize, height: usize, most: usize) -> (usize, usize) {
    if width <= most {
        (width, height)
    } else {
        (most, (height * most / width).max(1))
    }
}

/// Makes a plane of `channels` values per pixel smaller. Every new value is the mean of what it
/// covers.
pub fn shrink(data: &[u8], from: (usize, usize), to: (usize, usize), channels: usize) -> Vec<u8> {
    let span = |at: usize, from: usize, to: usize| {
        let start = at * from / to;
        start..((at + 1) * from / to).max(start + 1)
    };
    let mut out = Vec::with_capacity(to.0 * to.1 * channels);
    for y in 0..to.1 {
        let rows = span(y, from.1, to.1);
        for x in 0..to.0 {
            let columns = span(x, from.0, to.0);
            for channel in 0..channels {
                let sum: usize = rows
                    .clone()
                    .flat_map(|row| {
                        columns
                            .clone()
                            .map(move |column| (row * from.0 + column) * channels + channel)
                    })
                    .map(|place| usize::from(data[place]))
                    .sum();
                let count = rows.len() * columns.len();
                out.push(((sum + count / 2) / count) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinking_takes_the_mean() {
        assert_eq!(shrink(&[0, 10, 20, 30], (2, 2), (1, 1), 1), [15]);
        assert_eq!(shrink(&[1, 2, 3, 4, 5, 6], (2, 1), (1, 1), 3), [3, 4, 5]);
        assert_eq!(shrink(&[7], (1, 1), (2, 2), 1), [7; 4]);
        assert_eq!(fitted(1_920, 1_080, 640), (640, 360));
        assert_eq!(fitted(320, 240, 640), (320, 240));
    }
}
