use super::manifest::{sha256_hex, Graph};
use super::session::{extract, open_graph, ProviderPreference};
use image::imageops::{crop_imm, resize, FilterType};
use ort::value::Tensor;

const MODEL: &[u8] = include_bytes!("../../assets/korean/rec.onnx");
const LABELS: &str = include_str!("../../assets/korean/dict.txt");
const MODEL_SHA: &str = "322f140154c820fcb83c3d24cfe42c9ec70dd1a1834163306a7338136e4f1eaa";
const LABELS_SHA: &str = "a88071c68c01707489baa79ebe0405b7beb5cca229f4fc94cc3ef992328802d7";

fn verified(model: &[u8], labels: &str) -> bool {
    sha256_hex(model) == MODEL_SHA && sha256_hex(labels.as_bytes()) == LABELS_SHA
}

fn lines(image: &image::GrayImage) -> Vec<(u32, u32)> {
    let mut rows = Vec::new();
    let mut start = None;
    for (y, row) in image.rows().enumerate() {
        let y = y as u32;
        if row.filter(|pixel| pixel[0] < 150).take(3).count() == 3 {
            start.get_or_insert(y);
        } else if let Some(first) = start.take() {
            if y - first >= 6 {
                rows.push((first, y));
            }
        }
    }
    if let Some(first) = start {
        rows.push((first, image.height()));
    }
    rows
}

pub fn recognize(bytes: &[u8]) -> Option<(String, f64)> {
    let image = super::image::decode(bytes).ok()?.into_luma8();
    let rows = lines(&image);
    if rows.is_empty() || rows.len() > 64 || !verified(MODEL, LABELS) {
        return None;
    }
    let graph = Graph {
        bytes: MODEL,
        path: Default::default(),
        external: false,
    };
    let (mut session, _) = open_graph(&graph, ProviderPreference::Cpu).ok()?;
    let labels: Vec<_> = std::iter::once("")
        .chain(LABELS.lines())
        .chain([" "])
        .collect();
    let mut result = Vec::new();
    let mut confidence = 0.0;
    let mut count = 0;
    for (first, end) in rows {
        let pad = (end - first) / 5;
        let top = first.saturating_sub(pad);
        let height = (end + pad).min(image.height()) - top;
        let width = (image.width() * 48 / height).clamp(48, 1536);
        let line = crop_imm(&image, 0, top, image.width(), height).to_image();
        let scaled = resize(&line, width, 48, FilterType::Triangle);
        let plane: Vec<f32> = scaled
            .as_raw()
            .iter()
            .map(|v| f32::from(*v) / 127.5 - 1.0)
            .collect();
        let input = Tensor::from_array(([1, 3, 48, width as usize], plane.repeat(3))).ok()?;
        let outputs = session.run(ort::inputs![input]).ok()?;
        let tensor = extract(&outputs, "fetch_name_0").ok()?;
        if tensor.shape.last().copied()? != labels.len() as i64 {
            return None;
        }
        let mut previous = 0;
        let mut text = String::new();
        for frame in tensor.data.chunks_exact(labels.len()) {
            let (id, score) = frame.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
            if id != 0 && id != previous {
                text.push_str(labels[id]);
                confidence += f64::from(*score);
                count += 1;
            }
            previous = id;
        }
        if text.trim().is_empty() {
            return None;
        }
        result.push(text);
    }
    let mean = confidence / f64::from(count);
    (mean >= 0.75).then(|| (result.join("\n"), mean))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_korean_recognizer_is_pinned_and_reads_hangul() {
        assert!(!verified(b"tampered", LABELS));
        assert!(!verified(MODEL, "tampered"));
        let (text, confidence) =
            recognize(include_bytes!("../../assets/korean/korean.png")).unwrap();
        assert_eq!(text.replace(' ', ""), "한글문서테스트");
        assert!(confidence >= 0.75);
    }
}
