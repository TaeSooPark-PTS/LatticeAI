use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::image_index::{ImageEntry, ImageIndex};
use lattice_rag::onnx::fixture::{colour_vision_fixture, write_colour_vision_model};
use lattice_rag::onnx::{
    activate, active_dir, models_root, read_active, setup_model, sha256_hex, ImagePreprocess,
    ModelFetcher, ModelKind, ModelSpec, OrtVisionEncoder, Pooling, ProviderPreference, SetupFile,
    MODEL_FILE, TEXT_MODEL_FILE, TOKENIZER_FILE,
};
use lattice_rag::VisionEncoder;

fn png(colour: [u8; 3], width: u32, height: u32) -> Vec<u8> {
    let image = RgbImage::from_pixel(width, height, Rgb(colour));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Png)
        .expect("encode");
    out.into_inner()
}

fn jpeg(colour: [u8; 3]) -> Vec<u8> {
    let image = RgbImage::from_pixel(16, 12, Rgb(colour));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Jpeg)
        .expect("encode");
    out.into_inner()
}

fn close(left: &[f32], right: &[f32]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| (a - b).abs() < 2e-2)
}

fn unit(values: [f32; 3]) -> Vec<f32> {
    let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter().map(|v| v / norm).collect()
}

#[tokio::test]
async fn image_and_text_share_one_space() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_colour_vision_model(dir.path(), "tiny-vision").expect("fixture");
    let encoder = OrtVisionEncoder::open(dir.path(), ProviderPreference::Cpu).expect("open");
    assert_eq!(encoder.dimensions(), 3);
    assert_eq!(encoder.model_id(), "onnx-vision:tiny-vision:3");
    assert_eq!(encoder.report().provider, "cpu");
    let images = encoder
        .embed_images(vec![
            png([255, 0, 0], 20, 10),
            png([0, 255, 0], 9, 9),
            jpeg([0, 0, 255]),
        ])
        .await
        .expect("images");
    assert!(close(&images[0], &unit([1.0, -1.0, -1.0])), "{images:?}");
    assert!(close(&images[1], &unit([-1.0, 1.0, -1.0])), "{images:?}");
    assert!(close(&images[2], &unit([-1.0, -1.0, 1.0])), "{images:?}");
    let texts = encoder
        .embed_texts(vec!["red".into(), "blue".into()])
        .await
        .expect("texts");
    assert!(close(&texts[0], &unit([1.0, -1.0, -1.0])));
    assert!(close(&texts[1], &unit([-1.0, -1.0, 1.0])));
    assert!(encoder
        .embed_images(Vec::new())
        .await
        .expect("empty")
        .is_empty());
    assert!(encoder
        .embed_texts(Vec::new())
        .await
        .expect("empty")
        .is_empty());
    let many: Vec<Vec<u8>> = (0..11).map(|_| png([10, 200, 30], 4, 4)).collect();
    assert_eq!(encoder.embed_images(many).await.expect("batched").len(), 11);
}

#[tokio::test]
async fn text_query_finds_the_matching_image() {
    let dir = tempfile::tempdir().expect("tempdir");
    let model_dir = dir.path().join("model");
    write_colour_vision_model(&model_dir, "tiny-vision").expect("fixture");
    let encoder = OrtVisionEncoder::open(&model_dir, ProviderPreference::Auto).expect("open");
    let index = ImageIndex::open_in(dir.path()).expect("index");
    let photos = [
        ("sunset", [250, 20, 10]),
        ("forest", [10, 230, 40]),
        ("ocean", [5, 30, 240]),
    ];
    let bytes: Vec<Vec<u8>> = photos.iter().map(|(_, c)| png(*c, 32, 24)).collect();
    let vectors = encoder.embed_images(bytes.clone()).await.expect("embed");
    for ((name, _), (raw, vector)) in photos.iter().zip(bytes.iter().zip(&vectors)) {
        index
            .upsert(
                &ImageEntry {
                    owner: "owner@example.com".into(),
                    id: sha256_hex(raw),
                    source: format!("{name}.png"),
                    sha256: sha256_hex(raw),
                    width: 32,
                    height: 24,
                },
                &encoder.model_id(),
                vector,
            )
            .expect("upsert");
    }
    for (query, expected) in [
        ("blue", "ocean.png"),
        ("red", "sunset.png"),
        ("green", "forest.png"),
    ] {
        let query_vector = encoder
            .embed_texts(vec![query.into()])
            .await
            .expect("query")
            .remove(0);
        let hits = index
            .search("owner@example.com", &encoder.model_id(), &query_vector, 2)
            .expect("search");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].source, expected, "{query}: {hits:?}");
        assert!(hits[0].score > hits[1].score);
    }
    let foreign = index
        .search(
            "someone@example.com",
            &encoder.model_id(),
            &[1.0, 0.0, 0.0],
            5,
        )
        .expect("foreign");
    assert!(foreign.is_empty());
}

#[test]
fn tampered_or_missing_vision_models_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_colour_vision_model(dir.path(), "tiny-vision").expect("fixture");
    let path = dir.path().join(TEXT_MODEL_FILE);
    let mut bytes = std::fs::read(&path).expect("text model");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&path, bytes).expect("tamper");
    let error = OrtVisionEncoder::open(dir.path(), ProviderPreference::Cpu).expect_err("refused");
    assert!(
        error
            .to_string()
            .contains("sha256 mismatch for text_model.onnx"),
        "{error}"
    );
    let missing = OrtVisionEncoder::open(&dir.path().join("absent"), ProviderPreference::Cpu)
        .expect_err("absent");
    assert!(matches!(missing, HarnessError::Unsupported { .. }));
    let data = tempfile::tempdir().expect("data");
    let none = active_dir(data.path(), ModelKind::Vision).expect_err("none installed");
    assert!(matches!(none, HarnessError::Unsupported { .. }));
}

#[test]
fn wrong_kind_and_bad_images_are_reported() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_colour_vision_model(dir.path(), "tiny-vision").expect("fixture");
    let wrong = lattice_rag::OrtEmbedder::open(dir.path(), ProviderPreference::Cpu)
        .expect_err("vision is not an embedding model");
    assert!(matches!(wrong, HarnessError::InvalidInput { .. }));
    let encoder = OrtVisionEncoder::open(dir.path(), ProviderPreference::Cpu).expect("open");
    let bad = encoder
        .embed_images_blocking(&[b"definitely not a picture".to_vec()])
        .expect_err("undecodable");
    assert!(matches!(bad, HarnessError::InvalidInput { .. }));
}

struct MapFetcher {
    files: BTreeMap<String, Vec<u8>>,
}

impl ModelFetcher for MapFetcher {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(async move {
            let bytes = self
                .files
                .get(url)
                .ok_or_else(|| HarnessError::backend("fetch", format!("404 {url}"), false))?;
            std::fs::write(destination, bytes)
                .map_err(|e| HarnessError::internal(e.to_string()))?;
            Ok(bytes.len() as u64)
        })
    }
}

fn vision_spec(files: &[(&str, &[u8])], image: Option<ImagePreprocess>) -> ModelSpec {
    ModelSpec {
        name: "tiny-vision".into(),
        kind: ModelKind::Vision,
        dimensions: 3,
        max_length: 16,
        pooling: Pooling::Mean,
        query_prefix: String::new(),
        document_prefix: String::new(),
        output: None,
        text_output: None,
        image,
        caption: None,
        generation: None,
        files: files
            .iter()
            .map(|(path, bytes)| SetupFile {
                path: (*path).into(),
                url: format!("mem://{path}"),
                sha256: sha256_hex(bytes),
                size: None,
            })
            .collect(),
    }
}

#[tokio::test]
async fn setup_installs_and_activates_a_vision_model() {
    let (image_model, text_model, tokenizer) = colour_vision_fixture();
    let fetcher = MapFetcher {
        files: BTreeMap::from([
            (format!("mem://{MODEL_FILE}"), image_model.clone()),
            (format!("mem://{TEXT_MODEL_FILE}"), text_model.clone()),
            (
                format!("mem://{TOKENIZER_FILE}"),
                tokenizer.clone().into_bytes(),
            ),
        ]),
    };
    let data = tempfile::tempdir().expect("data");
    let root = models_root(data.path());
    let preprocess = Some(ImagePreprocess {
        size: 8,
        ..ImagePreprocess::siglip()
    });
    let no_text = vision_spec(
        &[
            (MODEL_FILE, &image_model),
            (TOKENIZER_FILE, tokenizer.as_bytes()),
        ],
        preprocess.clone(),
    );
    let refused = setup_model(&no_text, &root, &fetcher)
        .await
        .expect_err("needs text model");
    assert!(refused.to_string().contains(TEXT_MODEL_FILE), "{refused}");
    let files: [(&str, &[u8]); 3] = [
        (MODEL_FILE, &image_model),
        (TEXT_MODEL_FILE, &text_model),
        (TOKENIZER_FILE, tokenizer.as_bytes()),
    ];
    let no_image = vision_spec(&files, None);
    assert!(setup_model(&no_image, &root, &fetcher).await.is_err());
    let report = setup_model(&vision_spec(&files, preprocess), &root, &fetcher)
        .await
        .expect("setup");
    assert_eq!(report.kind, ModelKind::Vision);
    activate(&root, ModelKind::Vision, "tiny-vision").expect("activate");
    let active = read_active(&root).expect("active");
    assert_eq!(active.vision.as_deref(), Some("tiny-vision"));
    assert_eq!(active.embedding, None);
    let dir = active_dir(data.path(), ModelKind::Vision).expect("dir");
    let encoder = OrtVisionEncoder::open(&dir, ProviderPreference::Cpu).expect("open installed");
    let vector = encoder
        .embed_texts(vec!["green".into()])
        .await
        .expect("embed");
    assert!(close(&vector[0], &unit([-1.0, 1.0, -1.0])));
}
