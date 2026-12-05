use std::io::Cursor;
use std::path::{Path, PathBuf};

use base64::Engine as _;

pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_IMAGE_SIDE: u32 = 4096;

pub struct PreparedImage {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

impl Drop for PreparedImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn strip_data_url(raw: &str) -> &str {
    match raw.split_once(";base64,") {
        Some((head, tail)) if head.starts_with("data:") => tail,
        _ => raw,
    }
}

pub fn media_type(raw: &str) -> String {
    raw.trim()
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .map(|(head, _)| head.trim())
        .filter(|head| head.starts_with("image/"))
        .unwrap_or("image/unknown")
        .to_string()
}

pub fn decode_base64_image(raw: &str) -> Result<image::DynamicImage, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(strip_data_url(raw.trim()).as_bytes())
        .map_err(|error| format!("image is not valid base64: {error}"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("image is larger than {MAX_IMAGE_BYTES} bytes"));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("image format could not be read: {error}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE * 4);
    limits.max_image_height = Some(MAX_IMAGE_SIDE * 4);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|error| format!("image decode failed: {error}"))
}

pub fn prepare_image(raw: &str, dir: &Path) -> Result<PreparedImage, String> {
    let decoded = decode_base64_image(raw)?;
    let resized = if decoded.width() > MAX_IMAGE_SIDE || decoded.height() > MAX_IMAGE_SIDE {
        decoded.resize(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let rgb = image::DynamicImage::ImageRgb8(resized.to_rgb8());
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|error| error.to_string())?;
    let name: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = dir.join(format!("vlm-{name}.png"));
    rgb.save_with_format(&path, image::ImageFormat::Png)
        .map_err(|error| format!("image encode failed: {error}"))?;
    Ok(PreparedImage {
        width: rgb.width(),
        height: rgb.height(),
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_base64(width: u32, height: u32) -> String {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::new(width, height));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("png");
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn images_become_rgb_png_files_that_clean_themselves_up() {
        let dir = tempfile::tempdir().expect("dir");
        let raw = format!("data:image/png;base64,{}", png_base64(3, 2));
        let prepared = prepare_image(&raw, dir.path()).expect("prepare");
        assert_eq!((prepared.width, prepared.height), (3, 2));
        let path = prepared.path.clone();
        let reread = image::open(&path).expect("reopen");
        assert_eq!(reread.color(), image::ColorType::Rgb8);
        drop(prepared);
        assert!(!path.exists());
    }

    #[test]
    fn media_type_reads_data_urls_and_defaults_for_bare_base64() {
        assert_eq!(media_type(" data:image/jpeg;base64,AAAA"), "image/jpeg");
        assert_eq!(media_type("data:text/plain;base64,AAAA"), "image/unknown");
        assert_eq!(media_type("iVBORw0KGgo="), "image/unknown");
    }

    #[test]
    fn oversized_images_are_scaled_and_garbage_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        let prepared =
            prepare_image(&png_base64(MAX_IMAGE_SIDE + 10, 8), dir.path()).expect("prepare");
        assert_eq!(prepared.width, MAX_IMAGE_SIDE);
        assert!(prepare_image("!!!", dir.path()).is_err());
        assert!(prepare_image("aGVsbG8=", dir.path()).is_err());
    }
}
