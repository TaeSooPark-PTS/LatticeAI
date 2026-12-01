use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, Limits, RgbImage};
use lattice_harness_api::{HarnessError, HarnessResult};

use super::manifest::{ImagePreprocess, ResizeMode};

pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_IMAGE_SIDE: u32 = 16_384;
pub const MAX_DECODE_ALLOC: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct PixelBatch {
    pub batch: usize,
    pub size: usize,
    pub data: Vec<f32>,
}

impl PixelBatch {
    pub fn shape(&self) -> [usize; 4] {
        [self.batch, 3, self.size, self.size]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}

pub fn decode(bytes: &[u8]) -> HarnessResult<DynamicImage> {
    if bytes.is_empty() {
        return Err(HarnessError::invalid("image is empty"));
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(HarnessError::invalid(format!(
            "image is {} bytes; the limit is {MAX_IMAGE_BYTES}",
            bytes.len()
        )));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| HarnessError::invalid(format!("image format: {error}")))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|error| HarnessError::invalid(format!("image decode: {error}")))
}

pub fn dimensions(bytes: &[u8]) -> HarnessResult<ImageSize> {
    let image = decode(bytes)?;
    Ok(ImageSize {
        width: image.width(),
        height: image.height(),
    })
}

fn scaled(value: u32, numerator: u32, denominator: u32) -> u32 {
    let wide = u64::from(value) * u64::from(numerator);
    let rounded = (wide + u64::from(denominator) / 2) / u64::from(denominator.max(1));
    u32::try_from(rounded).unwrap_or(u32::MAX).max(numerator)
}

pub fn resize(image: &DynamicImage, spec: &ImagePreprocess) -> RgbImage {
    let rgb = image.to_rgb8();
    let size = spec.size;
    match spec.resize {
        ResizeMode::Squash => image::imageops::resize(&rgb, size, size, FilterType::CatmullRom),
        ResizeMode::ShortestEdgeCrop => {
            let (width, height) = rgb.dimensions();
            let shortest = width.min(height).max(1);
            let new_width = scaled(width, size, shortest);
            let new_height = scaled(height, size, shortest);
            let resized =
                image::imageops::resize(&rgb, new_width, new_height, FilterType::CatmullRom);
            let left = (new_width - size) / 2;
            let top = (new_height - size) / 2;
            image::imageops::crop_imm(&resized, left, top, size, size).to_image()
        }
    }
}

pub fn normalize(rgb: &RgbImage, spec: &ImagePreprocess) -> Vec<f32> {
    let (width, height) = rgb.dimensions();
    let plane = (width as usize) * (height as usize);
    let mut out = vec![0.0_f32; plane * 3];
    for (index, pixel) in rgb.pixels().enumerate() {
        for channel in 0..3 {
            let value = f32::from(pixel.0[channel]) / 255.0;
            out[channel * plane + index] = (value - spec.mean[channel]) / spec.std[channel];
        }
    }
    out
}

pub fn preprocess(images: &[Vec<u8>], spec: &ImagePreprocess) -> HarnessResult<PixelBatch> {
    spec.validate()?;
    let size = spec.size as usize;
    let mut data = Vec::with_capacity(images.len() * 3 * size * size);
    for bytes in images {
        let image = decode(bytes)?;
        data.extend(normalize(&resize(&image, spec), spec));
    }
    Ok(PixelBatch {
        batch: images.len(),
        size,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb};

    fn png(width: u32, height: u32, paint: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let image = RgbImage::from_fn(width, height, |x, y| Rgb(paint(x, y)));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(image)
            .write_to(&mut out, ImageFormat::Png)
            .expect("encode");
        out.into_inner()
    }

    fn spec(size: u32, resize: ResizeMode) -> ImagePreprocess {
        ImagePreprocess {
            size,
            resize,
            mean: [0.5, 0.5, 0.5],
            std: [0.5, 0.5, 0.5],
            input: None,
        }
    }

    #[test]
    fn solid_colour_normalizes_to_channel_planes() {
        let batch = preprocess(
            &[png(10, 6, |_, _| [255, 0, 255])],
            &spec(4, ResizeMode::ShortestEdgeCrop),
        )
        .expect("preprocess");
        assert_eq!(batch.shape(), [1, 3, 4, 4]);
        assert_eq!(batch.data.len(), 48);
        assert!(batch.data[..16].iter().all(|v| (v - 1.0).abs() < 1e-5));
        assert!(batch.data[16..32].iter().all(|v| (v + 1.0).abs() < 1e-5));
        assert!(batch.data[32..].iter().all(|v| (v - 1.0).abs() < 1e-5));
    }

    #[test]
    fn shortest_edge_crop_keeps_the_centre() {
        let bytes = png(30, 10, |x, _| {
            if (10..20).contains(&x) {
                [255, 255, 255]
            } else {
                [0, 0, 0]
            }
        });
        let image = decode(&bytes).expect("decode");
        let cropped = resize(&image, &spec(10, ResizeMode::ShortestEdgeCrop));
        assert_eq!(cropped.dimensions(), (10, 10));
        let centre = cropped.get_pixel(5, 5).0;
        assert!(centre[0] > 200, "centre {centre:?}");
        let squashed = resize(&image, &spec(10, ResizeMode::Squash));
        assert_eq!(squashed.dimensions(), (10, 10));
        assert!(squashed.get_pixel(0, 5).0[0] < 60);
    }

    #[test]
    fn clip_statistics_are_applied_per_channel() {
        let clip = ImagePreprocess {
            size: 2,
            ..ImagePreprocess::clip()
        };
        let batch = preprocess(&[png(2, 2, |_, _| [0, 0, 0])], &clip).expect("preprocess");
        for channel in 0..3 {
            let expected = -clip.mean[channel] / clip.std[channel];
            assert!((batch.data[channel * 4] - expected).abs() < 1e-5);
        }
        assert_eq!(ImagePreprocess::siglip().resize, ResizeMode::Squash);
    }

    #[test]
    fn undecodable_or_oversized_input_is_invalid() {
        let bad = preprocess(&[b"not an image".to_vec()], &spec(4, ResizeMode::Squash));
        assert!(matches!(bad, Err(HarnessError::InvalidInput { .. })));
        assert!(matches!(
            decode(&[]),
            Err(HarnessError::InvalidInput { .. })
        ));
        let huge = vec![0_u8; MAX_IMAGE_BYTES + 1];
        assert!(matches!(
            decode(&huge),
            Err(HarnessError::InvalidInput { .. })
        ));
        let size = dimensions(&png(7, 3, |_, _| [1, 2, 3])).expect("size");
        assert_eq!((size.width, size.height), (7, 3));
    }

    #[test]
    fn invalid_statistics_are_refused() {
        let mut broken = spec(4, ResizeMode::Squash);
        broken.std = [0.0, 1.0, 1.0];
        assert!(broken.validate().is_err());
        assert!(spec(0, ResizeMode::Squash).validate().is_err());
        assert!(spec(4096, ResizeMode::Squash).validate().is_err());
    }
}
