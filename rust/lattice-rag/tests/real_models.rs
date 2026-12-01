use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use lattice_harness_api::modality::{CaptionRequest, ImageGenerationRequest};
use lattice_harness_api::retrieval::EmbedKind;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::onnx::catalog::recommended_spec;
use lattice_rag::onnx::{
    models_root, setup_model_observed, ModelFetcher, ModelKind, OrtCaptioner, OrtEmbedder,
    OrtImageGenerator, OrtReranker, OrtVisionEncoder, ProviderPreference, SetupObserver,
};

pub const SOURCE_ENV: &str = "LATTICE_REAL_MODELS_DIR";

struct LocalFetcher {
    source: PathBuf,
}

impl ModelFetcher for LocalFetcher {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        _destination: &'a Path,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(async move { Err(HarnessError::invalid(format!("{url} needs a file name"))) })
    }

    fn fetch_observed<'a>(
        &'a self,
        _url: &'a str,
        destination: &'a Path,
        file: &'a str,
        _observer: &'a dyn SetupObserver,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(async move {
            let source = self.source.join(file);
            std::fs::hard_link(&source, destination)
                .or_else(|_| std::fs::copy(&source, destination).map(|_| ()))
                .map_err(|error| {
                    HarnessError::internal(format!("{}: {error}", source.display()))
                })?;
            Ok(std::fs::metadata(destination)
                .map(|meta| meta.len())
                .unwrap_or(0))
        })
    }
}

struct Quiet;

impl SetupObserver for Quiet {}

fn picture() -> Vec<u8> {
    let mut image = RgbImage::from_pixel(256, 256, Rgb([90, 160, 230]));
    for y in 150..256 {
        for x in 0..256 {
            image.put_pixel(x, y, Rgb([60, 140, 60]));
        }
    }
    for y in 40..90 {
        for x in 170..220 {
            image.put_pixel(x, y, Rgb([250, 220, 60]));
        }
    }
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Png)
        .expect("png");
    out.into_inner()
}

async fn install(id: &str, data: &Path) -> Option<PathBuf> {
    let source = PathBuf::from(std::env::var(SOURCE_ENV).ok()?).join(id);
    if !source.is_dir() {
        eprintln!("skipping {id}: {} is missing", source.display());
        return None;
    }
    let spec = recommended_spec(id).expect("catalog entry");
    let report = setup_model_observed(&spec, &models_root(data), &LocalFetcher { source }, &Quiet)
        .await
        .expect("pinned SHA-256 must match the real files");
    Some(PathBuf::from(report.directory))
}

fn preference() -> ProviderPreference {
    match std::env::var("LATTICEAI_ONNX_PROVIDER").as_deref() {
        Ok("cpu") => ProviderPreference::Cpu,
        _ => ProviderPreference::Auto,
    }
}

#[tokio::test]
#[ignore = "needs LATTICE_REAL_MODELS_DIR with the pinned catalog files"]
async fn the_pinned_catalog_installs_and_runs_on_real_weights() {
    let data = tempfile::tempdir().expect("data");
    if let Some(dir) = install("all-minilm-l6-v2-q8", data.path()).await {
        let embedder = OrtEmbedder::open(&dir, preference()).expect("embedder");
        let texts = vec![
            "a cat sleeps on the sofa".to_string(),
            "a kitten naps on the couch".to_string(),
            "quarterly tax filing deadline".to_string(),
        ];
        let vectors = embedder
            .embed_blocking(&texts, EmbedKind::Document)
            .expect("embed");
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert_eq!(vectors[0].len(), 384);
        assert!(dot(&vectors[0], &vectors[1]) > dot(&vectors[0], &vectors[2]));
    }
    if let Some(dir) = install("ms-marco-minilm-l6-v2-q8", data.path()).await {
        let reranker = OrtReranker::open(&dir, preference()).expect("reranker");
        let scores = reranker
            .score_blocking(
                "how do cats sleep",
                &[
                    "Cats sleep up to sixteen hours a day.".into(),
                    "Tax forms are due in April.".into(),
                ],
            )
            .expect("score");
        assert!(scores[0] > scores[1], "{scores:?}");
    }
    if let Some(dir) = install("clip-vit-base-patch32-q8", data.path()).await {
        let encoder = OrtVisionEncoder::open(&dir, preference()).expect("vision");
        let image = encoder.embed_images_blocking(&[picture()]).expect("image");
        let texts = encoder
            .embed_texts_blocking(&[
                "a landscape with blue sky and green grass".into(),
                "a page of printed text".into(),
            ])
            .expect("texts");
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert_eq!(image[0].len(), 512);
        assert!(dot(&image[0], &texts[0]) > dot(&image[0], &texts[1]));
    }
    if let Some(dir) = install("vit-gpt2-image-captioning-q8", data.path()).await {
        let captioner = OrtCaptioner::open(&dir, preference()).expect("captioner");
        let caption = captioner
            .caption_blocking(&CaptionRequest {
                image: picture(),
                max_tokens: None,
            })
            .expect("caption");
        eprintln!("caption [{}]: {}", caption.provider, caption.text);
        assert!(caption.tokens > 0 && caption.text.split_whitespace().count() >= 2);
    }
    if let Some(dir) = install("sd-turbo", data.path()).await {
        let generator = OrtImageGenerator::open(&dir, preference()).expect("generator");
        let started = std::time::Instant::now();
        let image = generator
            .generate_blocking(&ImageGenerationRequest {
                prompt: "a red apple on a wooden table, studio photo".into(),
                negative_prompt: None,
                width: None,
                height: None,
                seed: Some(42),
                steps: Some(1),
            })
            .expect("generate");
        eprintln!(
            "generated {}x{} with {} in {:?}",
            image.width,
            image.height,
            image.provider,
            started.elapsed()
        );
        if let Ok(out) = std::env::var("LATTICE_REAL_OUTPUT") {
            std::fs::write(out, &image.png).expect("write");
        }
        assert_eq!((image.width, image.height), (512, 512));
        let pixels = image::load_from_memory(&image.png).expect("png").to_rgb8();
        let mean = pixels
            .pixels()
            .map(|pixel| f64::from(pixel.0[0]))
            .sum::<f64>()
            / f64::from(pixels.width() * pixels.height());
        let variance = pixels
            .pixels()
            .map(|pixel| (f64::from(pixel.0[0]) - mean).powi(2))
            .sum::<f64>()
            / f64::from(pixels.width() * pixels.height());
        assert!(variance > 25.0, "generated image is flat: {variance}");
    }
    let _ = ModelKind::ALL;
}
