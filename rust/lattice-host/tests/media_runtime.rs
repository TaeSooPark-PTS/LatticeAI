use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_auth::ExecutionLocation;
use lattice_base::resource::slots::UnifiedMemorySlots;
use lattice_base::resource::{MemoryProbe, MemorySample};
use lattice_harness_api::modality::{
    Caption, CaptionRequest, GeneratedImage, ImageCaptioner, ImageGenerationRequest,
    ImageGenerator, Modality, ModalityState,
};
use lattice_harness_api::model::SlotManager;
use lattice_harness_api::{ActionCode, BoxFuture, HarnessError, HarnessResult};
use lattice_host::gateway::harness::media_runtime::{
    verify_caption, verify_image, MediaLoader, MediaRuntime,
};
use lattice_rag::onnx::ModelKind;

const MB: u64 = 1024 * 1024;

struct StubCaptioner;

impl ImageCaptioner for StubCaptioner {
    fn model_id(&self) -> String {
        "onnx-caption:stub".into()
    }
    fn provider(&self) -> String {
        "cpu".into()
    }
    fn resident_mb(&self) -> u64 {
        1
    }
    fn caption(&self, _request: CaptionRequest) -> BoxFuture<'_, HarnessResult<Caption>> {
        Box::pin(async {
            Ok(Caption {
                text: "a stub".into(),
                model_id: "onnx-caption:stub".into(),
                tokens: 2,
                provider: "cpu".into(),
            })
        })
    }
}

struct StubGenerator;

impl ImageGenerator for StubGenerator {
    fn model_id(&self) -> String {
        "onnx-image-gen:stub".into()
    }
    fn provider(&self) -> String {
        "cpu".into()
    }
    fn resident_mb(&self) -> u64 {
        1
    }
    fn generate(
        &self,
        _request: ImageGenerationRequest,
    ) -> BoxFuture<'_, HarnessResult<GeneratedImage>> {
        Box::pin(async { Err(HarnessError::internal("unused")) })
    }
}

#[derive(Default)]
struct StubLoader {
    caption_bytes: Option<u64>,
    generator_bytes: Option<u64>,
    caption_loads: AtomicUsize,
    generator_loads: AtomicUsize,
    failure: Mutex<Option<HarnessError>>,
}

impl MediaLoader for StubLoader {
    fn location(&self) -> ExecutionLocation {
        ExecutionLocation::LocalOnly
    }

    fn installed(&self, kind: ModelKind) -> Option<(String, u64)> {
        match kind {
            ModelKind::Caption => self.caption_bytes.map(|bytes| ("stub".into(), bytes)),
            ModelKind::ImageGen => self.generator_bytes.map(|bytes| ("stub".into(), bytes)),
            _ => None,
        }
    }

    fn load_captioner(&self) -> HarnessResult<Arc<dyn ImageCaptioner>> {
        if let Some(error) = self.failure.lock().expect("failure").take() {
            return Err(error);
        }
        self.caption_loads.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(StubCaptioner))
    }

    fn load_generator(&self) -> HarnessResult<Arc<dyn ImageGenerator>> {
        self.generator_loads.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(StubGenerator))
    }
}

/// The stub sessions hold no real memory, so each reading shows room again.
struct FreedMemory(AtomicU64);

impl MemoryProbe for FreedMemory {
    fn sample(&self) -> MemorySample {
        MemorySample {
            process_bytes: None,
            available_bytes: Some(self.0.fetch_add(1 << 40, Ordering::SeqCst)),
        }
    }
}

fn runtime(loader: Arc<StubLoader>, total_mb: u64) -> (Arc<MediaRuntime>, Arc<UnifiedMemorySlots>) {
    let slots = Arc::new(UnifiedMemorySlots::with_probe(
        total_mb,
        1_000,
        Arc::new(FreedMemory(AtomicU64::new(0))),
    ));
    let media = Arc::new(
        MediaRuntime::new(loader, Arc::clone(&slots), true)
            .with_idle_ttl(Duration::from_secs(300), Duration::from_secs(60)),
    );
    (media, slots)
}

#[tokio::test]
async fn sessions_are_reused_released_before_heavy_loads_and_swept_when_idle() {
    let loader = Arc::new(StubLoader {
        caption_bytes: Some(800 * MB),
        generator_bytes: Some(1_600 * MB),
        ..StubLoader::default()
    });
    let (media, slots) = runtime(Arc::clone(&loader), 3_000);
    assert_eq!(
        media.status(Modality::ImageCaption).state,
        ModalityState::Installed
    );
    let lease = media.acquire_captioner().await.expect("caption");
    assert_eq!(slots.pressure().resident_mb, 1_000);
    media.release_captioner(lease).await;
    let again = media.acquire_captioner().await.expect("reuse");
    media.release_captioner(again).await;
    assert_eq!(loader.caption_loads.load(Ordering::SeqCst), 1);
    let status = media.status(Modality::ImageCaption);
    assert_eq!(status.state, ModalityState::Ready);
    assert!(status.resident);
    assert_eq!(status.model_id.as_deref(), Some("onnx-caption:stub"));

    let generator = media.acquire_generator().await.expect("generator");
    assert!(
        media.captioner().is_none(),
        "idle caption session released first"
    );
    assert_eq!(slots.pressure().resident_mb, 2_000);
    assert_eq!(media.sweep(Instant::now()), 0, "in-flight sessions stay");
    media.release_generator(generator).await;
    assert!(media.relieve_pressure());
    assert!(media.generator().is_none());
    assert_eq!(slots.pressure().resident_mb, 0);

    let lease = media.acquire_captioner().await.expect("reload");
    media.release_captioner(lease).await;
    assert_eq!(media.sweep(Instant::now()), 0);
    assert_eq!(media.sweep(Instant::now() + Duration::from_secs(301)), 1);
    assert!(media.captioner().is_none());
    assert_eq!(slots.pressure().resident_mb, 0);
}

#[tokio::test]
async fn missing_models_memory_pressure_and_load_failures_are_actionable() {
    let empty = Arc::new(StubLoader::default());
    let (media, _) = runtime(empty, 3_000);
    let missing = media.acquire_captioner().await.err().expect("missing");
    assert_eq!(missing.code, ActionCode::CaptionModelUnavailable);
    let missing = media.acquire_generator().await.err().expect("missing");
    assert_eq!(missing.code, ActionCode::ImageGenModelUnavailable);
    assert_eq!(
        media.status(Modality::ImageGeneration).state,
        ModalityState::NotInstalled
    );

    let huge = Arc::new(StubLoader {
        generator_bytes: Some(10_000 * MB),
        ..StubLoader::default()
    });
    let (media, slots) = runtime(huge, 3_000);
    let memory = media.acquire_generator().await.err().expect("too big");
    assert_eq!(memory.code, ActionCode::InsufficientMemory);
    assert!(memory.retryable);
    assert_eq!(slots.pressure().resident_mb, 0);

    let broken = Arc::new(StubLoader {
        caption_bytes: Some(MB),
        ..StubLoader::default()
    });
    *broken.failure.lock().expect("failure") = Some(HarnessError::unsupported("gone"));
    let (media, slots) = runtime(Arc::clone(&broken), 3_000);
    let unsupported = media.acquire_captioner().await.err().expect("unsupported");
    assert_eq!(unsupported.code, ActionCode::CaptionModelUnavailable);
    assert_eq!(
        slots.pressure().resident_mb,
        0,
        "failed loads release their slot"
    );
    *broken.failure.lock().expect("failure") = Some(HarnessError::backend(
        "onnx",
        "sha256 mismatch for model.onnx",
        false,
    ));
    let tampered = media.acquire_captioner().await.err().expect("tampered");
    assert_eq!(tampered.code, ActionCode::ChecksumMismatch);
    assert!(media.acquire_captioner().await.is_ok());

    let disabled = MediaRuntime::new(
        Arc::new(StubLoader {
            generator_bytes: Some(MB),
            ..StubLoader::default()
        }),
        Arc::new(UnifiedMemorySlots::new(3_000, 1_000)),
        false,
    );
    assert_eq!(
        disabled.status(Modality::ImageGeneration).state,
        ModalityState::Disabled
    );
    let refused = Arc::new(disabled)
        .acquire_generator()
        .await
        .err()
        .expect("off");
    assert_eq!(refused.code, ActionCode::PolicyDenied);
}

#[test]
fn verification_fails_closed_on_degenerate_outputs() {
    assert!(verify_caption("a dog runs across a field").is_empty());
    assert!(!verify_caption("   ").is_empty());
    assert!(!verify_caption("...").is_empty());
    assert!(!verify_caption("dog dog dog dog dog dog cat").is_empty());
    assert!(!verify_caption("bad\u{7}text").is_empty());
    assert!(!verify_caption(&"long ".repeat(200)).is_empty());
    assert!(!verify_image(b"not png", 8, 8).is_empty());
    let flat = image::RgbImage::from_pixel(8, 8, image::Rgb([9, 9, 9]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(flat)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png");
    let flat = out.into_inner();
    assert!(!verify_image(&flat, 8, 8).is_empty());
    assert!(!verify_image(&flat, 16, 8).is_empty());
    let mut noisy = image::RgbImage::new(8, 8);
    for (index, pixel) in noisy.pixels_mut().enumerate() {
        *pixel = image::Rgb([(index * 37 % 256) as u8, 0, 255]);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(noisy)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png");
    assert!(verify_image(&out.into_inner(), 8, 8).is_empty());
}
