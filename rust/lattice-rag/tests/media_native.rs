use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use lattice_harness_api::modality::{
    CaptionRequest, ImageCaptioner, ImageGenerationRequest, ImageGenerator,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::onnx::fixture_media::MediaFixture;
use lattice_rag::onnx::{
    activate, active_dir, load_verified, models_root, read_active, setup_model,
    setup_model_observed, ModelFetcher, ModelKind, ModelSpec, OrtCaptioner, OrtImageGenerator,
    ProviderPreference, SetupFile, SetupObserver, SetupPhase, PART_SUFFIX,
};

fn png(colour: [u8; 3]) -> Vec<u8> {
    let image = RgbImage::from_pixel(16, 12, Rgb(colour));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Png)
        .expect("png");
    out.into_inner()
}

struct MapFetcher {
    files: BTreeMap<String, Vec<u8>>,
    seen: Mutex<Vec<String>>,
}

impl MapFetcher {
    fn from(fixture: &MediaFixture) -> Self {
        Self {
            files: fixture
                .files
                .iter()
                .map(|(path, bytes)| (format!("mem://{path}"), bytes.clone()))
                .collect(),
            seen: Mutex::new(Vec::new()),
        }
    }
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
            self.seen
                .lock()
                .expect("seen")
                .push(destination.display().to_string());
            std::fs::write(destination, bytes)
                .map_err(|e| HarnessError::internal(e.to_string()))?;
            Ok(bytes.len() as u64)
        })
    }
}

fn spec_of(fixture: &MediaFixture) -> ModelSpec {
    let manifest = fixture.manifest();
    ModelSpec {
        name: manifest.name.clone(),
        kind: manifest.kind,
        dimensions: 0,
        max_length: manifest.max_length,
        pooling: manifest.pooling,
        query_prefix: String::new(),
        document_prefix: String::new(),
        output: None,
        text_output: None,
        image: manifest.image.clone(),
        caption: manifest.caption.clone(),
        generation: manifest.generation.clone(),
        files: manifest
            .files
            .iter()
            .zip(&fixture.files)
            .map(|(file, (_, bytes))| SetupFile {
                path: file.path.clone(),
                url: format!("mem://{}", file.path),
                sha256: file.sha256.clone(),
                size: Some(bytes.len() as u64),
            })
            .collect(),
    }
}

#[derive(Default)]
struct Recorder {
    phases: Mutex<Vec<SetupPhase>>,
    cancel_after: Option<usize>,
    files: AtomicUsize,
    available: Option<u64>,
    cancelled: AtomicBool,
}

impl SetupObserver for Recorder {
    fn phase(&self, phase: SetupPhase, _file: Option<&str>) {
        self.phases.lock().expect("phases").push(phase);
        if phase == SetupPhase::Downloading {
            let seen = self.files.fetch_add(1, Ordering::SeqCst) + 1;
            if self.cancel_after.is_some_and(|limit| seen > limit) {
                self.cancelled.store(true, Ordering::SeqCst);
            }
        }
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn available_bytes(&self, dir: &Path) -> Option<u64> {
        self.available.or_else(|| fs4::available_space(dir).ok())
    }
}

#[tokio::test]
async fn a_caption_model_installs_through_part_files_and_describes_colours() {
    let fixture = MediaFixture::caption("tiny-caption");
    let fetcher = MapFetcher::from(&fixture);
    let data = tempfile::tempdir().expect("data");
    let root = models_root(data.path());
    let recorder = Recorder::default();
    let report = setup_model_observed(&spec_of(&fixture), &root, &fetcher, &recorder)
        .await
        .expect("setup");
    assert_eq!(report.kind, ModelKind::Caption);
    assert!(fetcher
        .seen
        .lock()
        .expect("seen")
        .iter()
        .all(|path| path.ends_with(PART_SUFFIX)));
    let phases = recorder.phases.lock().expect("phases").clone();
    assert_eq!(phases.first(), Some(&SetupPhase::Preflight));
    assert_eq!(phases.last(), Some(&SetupPhase::Done));
    assert!(phases.contains(&SetupPhase::Verifying));
    let installed = std::fs::read_dir(root.join("tiny-caption"))
        .expect("installed")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(installed.iter().all(|name| !name.ends_with(PART_SUFFIX)));
    activate(&root, ModelKind::Caption, "tiny-caption").expect("activate");
    let active = read_active(&root).expect("active");
    assert_eq!(active.caption.as_deref(), Some("tiny-caption"));
    assert_eq!(active.vision, None);
    let dir = active_dir(data.path(), ModelKind::Caption).expect("dir");
    let captioner = OrtCaptioner::open(&dir, ProviderPreference::Cpu).expect("open");
    assert_eq!(captioner.model_id(), "onnx-caption:tiny-caption");
    assert_eq!(captioner.provider(), "cpu");
    assert!(captioner.resident_mb() >= 1);
    for (colour, word) in [
        ([250, 5, 5], "red"),
        ([5, 250, 5], "green"),
        ([5, 5, 250], "blue"),
    ] {
        let caption = captioner
            .caption(CaptionRequest {
                image: png(colour),
                max_tokens: None,
            })
            .await
            .expect("caption");
        assert_eq!(caption.text, word);
        assert_eq!(caption.tokens, 1);
    }
    let refused = captioner
        .caption_blocking(&CaptionRequest {
            image: b"not an image".to_vec(),
            max_tokens: Some(4),
        })
        .expect_err("garbage");
    assert!(matches!(refused, HarnessError::InvalidInput { .. }));
}

#[tokio::test]
async fn a_generation_model_is_seeded_prompt_dependent_and_size_checked() {
    let fixture = MediaFixture::generation("tiny-gen");
    let fetcher = MapFetcher::from(&fixture);
    let data = tempfile::tempdir().expect("data");
    let root = models_root(data.path());
    setup_model(&spec_of(&fixture), &root, &fetcher)
        .await
        .expect("setup");
    activate(&root, ModelKind::ImageGen, "tiny-gen").expect("activate");
    let dir = active_dir(data.path(), ModelKind::ImageGen).expect("dir");
    let generator = OrtImageGenerator::open(&dir, ProviderPreference::Cpu).expect("open");
    assert_eq!(generator.model_id(), "onnx-image-gen:tiny-gen");
    let request = |prompt: &str, seed: u64| ImageGenerationRequest {
        prompt: prompt.into(),
        negative_prompt: None,
        width: None,
        height: None,
        seed: Some(seed),
        steps: None,
    };
    let first = generator
        .generate(request("sunrise", 7))
        .await
        .expect("generate");
    assert_eq!(
        (first.width, first.height, first.seed, first.steps),
        (8, 8, 7, 1)
    );
    let decoded = image::load_from_memory(&first.png).expect("png").to_rgb8();
    assert_eq!(decoded.dimensions(), (8, 8));
    let again = generator
        .generate(request("sunrise", 7))
        .await
        .expect("again");
    assert_eq!(first.png, again.png);
    let other_seed = generator
        .generate(request("sunrise", 8))
        .await
        .expect("seed");
    assert_ne!(first.png, other_seed.png);
    let other_prompt = generator
        .generate(request("midnight", 7))
        .await
        .expect("prompt");
    assert_ne!(first.png, other_prompt.png);
    let wide = generator
        .generate_blocking(&ImageGenerationRequest {
            width: Some(16),
            height: Some(8),
            steps: Some(2),
            ..request("sunrise", 1)
        })
        .expect("wide");
    assert_eq!((wide.width, wide.height, wide.steps), (16, 8, 2));
    for bad in [
        ImageGenerationRequest {
            width: Some(12),
            ..request("sunrise", 1)
        },
        ImageGenerationRequest {
            steps: Some(9),
            ..request("sunrise", 1)
        },
        request("   ", 1),
    ] {
        assert!(matches!(
            generator.generate_blocking(&bad),
            Err(HarnessError::InvalidInput { .. })
        ));
    }
}

#[tokio::test]
async fn classifier_free_guidance_runs_a_doubled_batch() {
    let mut fixture = MediaFixture::generation("tiny-guided");
    if let Some(generation) = fixture.generation.as_mut() {
        generation.guidance_scale = 2.0;
    }
    let data = tempfile::tempdir().expect("data");
    let dir = data.path().join("tiny-guided");
    fixture.write(&dir).expect("write");
    let generator = OrtImageGenerator::open(&dir, ProviderPreference::Cpu).expect("open");
    let guided = generator
        .generate_blocking(&ImageGenerationRequest {
            prompt: "sunrise".into(),
            negative_prompt: Some("midnight".into()),
            width: None,
            height: None,
            seed: Some(3),
            steps: Some(2),
        })
        .expect("guided");
    assert_eq!(guided.steps, 2);
    assert!(image::load_from_memory(&guided.png).is_ok());
}

#[tokio::test]
async fn setup_refuses_low_disk_cancels_cleanly_and_discards_bad_checksums() {
    let fixture = MediaFixture::caption("tiny-caption");
    let fetcher = MapFetcher::from(&fixture);
    let data = tempfile::tempdir().expect("data");
    let root = models_root(data.path());
    let spec = spec_of(&fixture);
    let low = Recorder {
        available: Some(1),
        ..Recorder::default()
    };
    let disk = setup_model_observed(&spec, &root, &fetcher, &low)
        .await
        .expect_err("low disk");
    assert!(matches!(
        disk,
        HarnessError::BudgetExceeded { ref budget, .. } if budget == "disk_space"
    ));
    assert!(fetcher.seen.lock().expect("seen").is_empty());
    let cancel = Recorder {
        cancel_after: Some(1),
        ..Recorder::default()
    };
    let cancelled = setup_model_observed(&spec, &root, &fetcher, &cancel)
        .await
        .expect_err("cancelled");
    assert!(matches!(cancelled, HarnessError::Cancelled { .. }));
    assert!(!root.join("tiny-caption").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&root)
        .expect("root")
        .filter_map(Result::ok)
        .collect();
    assert!(leftovers.is_empty(), "staging must be removed");
    let mut tampered = spec.clone();
    tampered.files[0].sha256 = "0".repeat(64);
    let mismatch = setup_model(&tampered, &root, &fetcher)
        .await
        .expect_err("checksum");
    assert!(
        mismatch.to_string().contains("sha256 mismatch"),
        "{mismatch}"
    );
    assert!(!root.join("tiny-caption").exists());
    let installed = setup_model(&spec, &root, &fetcher).await.expect("install");
    assert!(!installed.replaced);
    std::fs::write(
        root.join("tiny-caption").join("decoder_model.onnx"),
        b"swapped",
    )
    .expect("tamper");
    let refused = match load_verified(&root.join("tiny-caption"), ModelKind::Caption) {
        Ok(_) => panic!("a tampered install must be refused"),
        Err(error) => error,
    };
    assert!(refused.to_string().contains("sha256 mismatch"));
}

#[test]
fn manifests_keep_caption_and_generation_blocks_on_their_own_kinds() {
    let mut caption = MediaFixture::caption("c").manifest();
    caption.validate().expect("caption ok");
    caption.generation = MediaFixture::generation("g").generation;
    assert!(caption.validate().is_err());
    let mut generation = MediaFixture::generation("g").manifest();
    generation.validate().expect("generation ok");
    generation.caption = MediaFixture::caption("c").caption;
    assert!(generation.validate().is_err());
    let mut no_block = MediaFixture::caption("c").manifest();
    no_block.caption = None;
    assert!(no_block.validate().is_err());
    let mut no_image = MediaFixture::caption("c").manifest();
    no_image.image = None;
    assert!(no_image.validate().is_err());
    let mut missing = MediaFixture::generation("g").manifest();
    missing.files.retain(|file| file.path != "unet.onnx");
    assert!(missing.validate().is_err());
    assert_eq!(ModelKind::parse("image_gen"), Some(ModelKind::ImageGen));
    assert_eq!(ModelKind::parse("caption"), Some(ModelKind::Caption));
    assert_eq!(ModelKind::parse("audio"), None);
}

#[test]
fn an_accelerator_that_fails_at_inference_falls_back_to_a_verified_cpu_session() {
    use lattice_rag::onnx::fixture::embedding_model;
    use lattice_rag::onnx::resilient::{GraphSource, OnnxSession};
    use lattice_rag::onnx::session::{integer_input, open_graph};
    use lattice_rag::onnx::{sha256_hex, SessionReport};
    use std::sync::atomic::AtomicUsize;

    let dir = tempfile::tempdir().expect("dir");
    let model = embedding_model(&[0.5; 12], 3, 4);
    let path = dir.path().join("model.onnx");
    std::fs::write(&path, &model).expect("write");
    let graph = lattice_rag::onnx::manifest::Graph {
        bytes: &model,
        path: path.clone(),
        external: false,
    };
    let (session, _) = open_graph(&graph, ProviderPreference::Cpu).expect("open");
    let source = GraphSource {
        path: path.clone(),
        sha256: sha256_hex(&model),
        external: false,
    };
    let wrapped = OnnxSession::new(
        session,
        SessionReport {
            provider: "coreml".into(),
            fallback: None,
        },
        source.clone(),
    );
    let calls = AtomicUsize::new(0);
    let output = wrapped
        .run(
            |_| {
                let first = calls.fetch_add(1, Ordering::SeqCst) == 0;
                let name = if first { "not_an_input" } else { "input_ids" };
                Ok(vec![
                    (name.to_string(), integer_input(vec![1, 2], &[1, 2], None)?),
                    (
                        "attention_mask".to_string(),
                        integer_input(vec![1, 2], &[1, 1], None)?,
                    ),
                ])
            },
            "last_hidden_state",
        )
        .expect("cpu retry succeeds");
    assert_eq!(output.shape, vec![1, 2, 4]);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let report = wrapped.report();
    assert_eq!(report.provider, "cpu");
    assert!(report
        .fallback
        .as_deref()
        .is_some_and(|text| text.starts_with("coreml")));
    let failing = wrapped
        .run(
            |_| {
                Ok(vec![(
                    "nope".to_string(),
                    integer_input(vec![1], &[1], None)?,
                )])
            },
            "last_hidden_state",
        )
        .expect_err("cpu failures are not retried");
    assert!(failing.to_string().contains("onnx inference"));
    std::fs::write(&path, b"tampered").expect("tamper");
    let refused = match source.reopen_cpu() {
        Ok(_) => panic!("a tampered graph must not reopen"),
        Err(error) => error,
    };
    assert!(refused.to_string().contains("sha256 mismatch"));
}
