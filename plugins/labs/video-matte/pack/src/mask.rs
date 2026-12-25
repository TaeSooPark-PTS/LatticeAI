//! Pictures that mark the subject by hand.

use lattice_pack_sdk::{PackError, PackResult};

use crate::plane::{hands, Size};

const MAX_SIDE: u32 = 8_192;

/// Reads which pixels are marked: opaque ones, or white ones when nothing is transparent.
pub fn read(bytes: &[u8]) -> PackResult<(Size, Vec<bool>)> {
    let bad = |error: png::DecodingError| PackError::invalid(format!("PNG: {error}"));
    let limits = png::Limits { bytes: 1 << 30 };
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(bad)?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width.max(height) > MAX_SIDE {
        return Err(PackError::invalid("the mask is larger than 8K"));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| PackError::invalid("PNG: too large"))?;
    let mut data = vec![0; size];
    let info = reader.next_frame(&mut data).map_err(bad)?;
    let channels = info.color_type.samples();
    let pixels = data[..info.buffer_size()].chunks_exact(channels);
    let clear = matches!(channels, 2 | 4) && pixels.clone().any(|pixel| pixel[channels - 1] < 128);
    let marks = pixels
        .map(|pixel| {
            if clear {
                pixel[channels - 1] > 127
            } else {
                let colors = &pixel[..if channels > 2 { 3 } else { 1 }];
                let sum: usize = colors.iter().map(|value| usize::from(*value)).sum();
                sum > 127 * colors.len()
            }
        })
        .collect();
    Ok(((width as usize, height as usize), marks))
}

/// Writes a gray or colored picture.
pub fn write((width, height): Size, data: &[u8], colored: bool) -> PackResult<Vec<u8>> {
    let bad = |error: png::EncodingError| PackError::internal(format!("PNG: {error}"));
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width as u32, height as u32);
    encoder.set_color(if colored {
        png::ColorType::Rgb
    } else {
        png::ColorType::Grayscale
    });
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(bad)?;
    writer.write_image_data(data).map_err(bad)?;
    writer.finish().map_err(bad)?;
    Ok(file)
}

/// Marks in another size: a pixel is marked when half of what it covers is.
pub fn resized(marks: &[bool], from: Size, to: Size) -> Vec<bool> {
    let span = |at: usize, from: usize, to: usize| {
        let start = at * from / to;
        start..((at + 1) * from / to).max(start + 1)
    };
    let mut out = vec![false; to.0 * to.1];
    let strip = to.1.div_ceil(hands());
    std::thread::scope(|scope| {
        for (part, out) in out.chunks_mut(strip * to.0).enumerate() {
            scope.spawn(move || {
                for (at, out) in out.iter_mut().enumerate() {
                    let rows = span(part * strip + at / to.0, from.1, to.1);
                    let columns = span(at % to.0, from.0, to.0);
                    let all = rows.len() * columns.len();
                    let marked = rows
                        .flat_map(|row| columns.clone().map(move |column| row * from.0 + column))
                        .filter(|place| marks[*place])
                        .count();
                    *out = 2 * marked >= all;
                }
            });
        }
    });
    out
}

/// The last number in a file name, such as 120 in `mask-0120.png`.
pub fn number(name: &str) -> Option<u64> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let end = stem.rfind(|c: char| c.is_ascii_digit())? + 1;
    let start = stem[..end]
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |at| {
            at + stem[at..].chars().next().map_or(1, char::len_utf8)
        });
    stem[start..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_the_frame() {
        assert_eq!(number("mask-0120.png"), Some(120));
        assert_eq!(number("7.png"), Some(7));
        assert_eq!(number("장면2-프레임15.png"), Some(15));
        assert_eq!(number("mask.png"), None);
    }
}
