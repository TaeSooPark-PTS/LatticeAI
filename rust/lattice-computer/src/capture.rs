use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use lattice_harness_api::computer::{
    CaptureRequest, CaptureResult, DisplayInfo, InspectRequest, LogicalPoint, LogicalRect,
    ScreenCapturer, UiInspector,
};
use lattice_harness_api::ids::HandleId;
use lattice_harness_api::tool::OutputHandle;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use sha2::{Digest, Sha256};

use crate::coords::{self, PixelRect};
use crate::png;
use crate::roi_diff::{self, DiffConfig, Frame};

const HISTORY: usize = 32;
const REDACT_ELEMENTS: usize = 600;
const REDACT_DEPTH: u32 = 24;
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[derive(Debug, Clone, PartialEq)]
pub struct GrabPlan {
    pub display: DisplayInfo,
    pub region: LogicalRect,
    pub native: PixelRect,
    pub width: u32,
    pub height: u32,
    pub app_bundle_id: Option<String>,
}

pub trait FrameSource: Send + Sync + 'static {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>>;
    fn app_region(&self, bundle_id: &str) -> HarnessResult<LogicalRect>;
    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame>;
}

pub fn estimate_vision_tokens(width: u32, height: u32) -> u32 {
    let pixels = u64::from(width) * u64::from(height);
    pixels.div_ceil(750).min(u64::from(u32::MAX)) as u32
}

pub fn plan_capture(
    displays: &[DisplayInfo],
    request: &CaptureRequest,
    app_region: Option<LogicalRect>,
) -> HarnessResult<GrabPlan> {
    if request.max_edge_px == 0 {
        return Err(HarnessError::invalid("max_edge_px must be positive"));
    }
    let main = displays
        .first()
        .ok_or_else(|| HarnessError::not_found("an active display"))?;
    let wanted = match (request.region, app_region) {
        (Some(region), _) => region,
        (None, Some(region)) => region,
        (None, None) if request.app_bundle_id.is_none() => main.logical,
        (None, None) => {
            return Err(HarnessError::invalid(
                "app capture requested without a resolved window region",
            ))
        }
    };
    let display = coords::resolve_display(displays, None, wanted.center()).or_else(|_| {
        coords::resolve_display(
            displays,
            None,
            LogicalPoint {
                x: wanted.x,
                y: wanted.y,
            },
        )
    })?;
    let region = coords::clip_to_display(&display, wanted)?;
    let native = coords::region_pixels(&display, region);
    let (width, height) = coords::fit_within(native.width, native.height, request.max_edge_px);
    Ok(GrabPlan {
        display,
        region,
        native,
        width,
        height,
        app_bundle_id: request.app_bundle_id.clone(),
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in &digest[..] {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn storage(detail: String) -> HarnessError {
    HarnessError::Storage { detail }
}

#[derive(Debug, Clone)]
pub struct CaptureStore {
    dir: PathBuf,
}

impl CaptureStore {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            dir: data_dir.as_ref().join("captures"),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn store(&self, frame: &Frame) -> HarnessResult<OutputHandle> {
        let bytes = png::encode(frame)?;
        let sha256 = sha256_hex(&bytes);
        let id = format!("capture-{}", &sha256[..24]);
        fs::create_dir_all(&self.dir)
            .map_err(|error| storage(format!("create {}: {error}", self.dir.display())))?;
        let path = self.dir.join(format!("{id}.png"));
        let staging = self.dir.join(format!(".{id}.png.partial"));
        fs::write(&staging, &bytes)
            .map_err(|error| storage(format!("write {}: {error}", staging.display())))?;
        fs::rename(&staging, &path)
            .map_err(|error| storage(format!("rename {}: {error}", path.display())))?;
        Ok(OutputHandle {
            id: HandleId::new(id),
            path: path.to_string_lossy().into_owned(),
            bytes: bytes.len() as u64,
            sha256,
            media_type: "image/png".to_string(),
        })
    }
}

struct Stored {
    id: HandleId,
    region: LogicalRect,
    frame: Frame,
}

pub struct RegionCapturer {
    source: Arc<dyn FrameSource>,
    inspector: Option<Arc<dyn UiInspector>>,
    store: CaptureStore,
    diff: DiffConfig,
    history: Mutex<VecDeque<Stored>>,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl RegionCapturer {
    pub fn new(source: Arc<dyn FrameSource>, data_dir: impl AsRef<Path>) -> Self {
        Self {
            source,
            inspector: None,
            store: CaptureStore::new(data_dir),
            diff: DiffConfig::default(),
            history: Mutex::new(VecDeque::new()),
        }
    }

    pub fn with_inspector(mut self, inspector: Arc<dyn UiInspector>) -> Self {
        self.inspector = Some(inspector);
        self
    }

    pub fn with_diff(mut self, diff: DiffConfig) -> Self {
        self.diff = diff;
        self
    }

    pub fn store(&self) -> &CaptureStore {
        &self.store
    }

    async fn secure_frames(&self, request: &CaptureRequest) -> HarnessResult<Vec<LogicalRect>> {
        let inspector = self.inspector.as_ref().ok_or_else(|| {
            HarnessError::unsupported("secure-element redaction without a UI inspector")
        })?;
        let snapshot = inspector
            .inspect(InspectRequest {
                app_bundle_id: request.app_bundle_id.clone(),
                max_elements: REDACT_ELEMENTS,
                max_depth: REDACT_DEPTH,
                roles: Vec::new(),
            })
            .await?;
        Ok(snapshot
            .elements
            .into_iter()
            .filter(|element| element.secure)
            .map(|element| element.frame)
            .collect())
    }

    async fn grab(&self, request: &CaptureRequest) -> HarnessResult<(GrabPlan, Frame)> {
        let source = self.source.clone();
        let request = request.clone();
        tokio::task::spawn_blocking(move || {
            let displays = source.displays()?;
            let app_region = match (&request.region, &request.app_bundle_id) {
                (None, Some(bundle)) => Some(source.app_region(bundle)?),
                _ => None,
            };
            let plan = plan_capture(&displays, &request, app_region)?;
            let frame = source.grab(&plan)?;
            let frame = frame.resized(plan.width, plan.height);
            Ok((plan, frame))
        })
        .await
        .map_err(|error| HarnessError::internal(format!("capture task failed: {error}")))?
    }

    fn baseline(&self, previous: &HandleId) -> HarnessResult<(LogicalRect, Frame)> {
        guard(&self.history)
            .iter()
            .find(|stored| &stored.id == previous)
            .map(|stored| (stored.region, stored.frame.clone()))
            .ok_or_else(|| HarnessError::not_found(format!("capture baseline {previous}")))
    }

    fn remember(&self, id: HandleId, region: LogicalRect, frame: Frame) {
        let mut history = guard(&self.history);
        history.retain(|stored| stored.id != id);
        history.push_front(Stored { id, region, frame });
        history.truncate(HISTORY);
    }

    async fn run(&self, request: CaptureRequest) -> HarnessResult<CaptureResult> {
        let secure = if request.redact_secure {
            self.secure_frames(&request).await?
        } else {
            Vec::new()
        };
        let (plan, mut frame) = self.grab(&request).await?;
        for rect in secure {
            if let Some(pixels) = coords::frame_rect(plan.region, frame.width, frame.height, rect) {
                frame.fill(pixels, BLACK);
            }
        }
        let mut changed_regions = vec![plan.region];
        if let Some(previous) = &request.previous {
            let (region, baseline) = self.baseline(previous)?;
            if region == plan.region {
                let report = roi_diff::diff(&baseline, &frame, self.diff);
                if report.unchanged {
                    return Ok(CaptureResult {
                        handle: None,
                        region: plan.region,
                        changed_regions: Vec::new(),
                        unchanged: true,
                        pixel_width: frame.width,
                        pixel_height: frame.height,
                        estimated_vision_tokens: 0,
                    });
                }
                changed_regions = report
                    .changed_tiles
                    .into_iter()
                    .map(|tile| coords::logical_rect(plan.region, frame.width, frame.height, tile))
                    .collect();
            }
        }
        let store = self.store.clone();
        let (handle, frame) =
            tokio::task::spawn_blocking(move || store.store(&frame).map(|handle| (handle, frame)))
                .await
                .map_err(|error| {
                    HarnessError::internal(format!("capture store task failed: {error}"))
                })??;
        let (width, height) = (frame.width, frame.height);
        self.remember(handle.id.clone(), plan.region, frame);
        Ok(CaptureResult {
            handle: Some(handle),
            region: plan.region,
            changed_regions,
            unchanged: false,
            pixel_width: width,
            pixel_height: height,
            estimated_vision_tokens: estimate_vision_tokens(width, height),
        })
    }
}

impl ScreenCapturer for RegionCapturer {
    fn capture<'a>(
        &'a self,
        request: CaptureRequest,
    ) -> BoxFuture<'a, HarnessResult<CaptureResult>> {
        Box::pin(async move { self.run(request).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32, x: f64) -> DisplayInfo {
        DisplayInfo {
            display_id: id,
            scale_factor: 2.0,
            logical: LogicalRect {
                x,
                y: 0.0,
                width: 1000.0,
                height: 500.0,
            },
            pixel_width: 2000,
            pixel_height: 1000,
        }
    }

    fn request(region: Option<LogicalRect>, app: Option<&str>) -> CaptureRequest {
        CaptureRequest {
            region,
            app_bundle_id: app.map(str::to_string),
            max_edge_px: 512,
            previous: None,
            redact_secure: false,
        }
    }

    #[test]
    fn whole_display_only_when_region_and_app_are_both_absent() {
        let displays = [display(1, 0.0), display(2, 1000.0)];
        let whole = plan_capture(&displays, &request(None, None), None).expect("plan");
        assert_eq!(whole.region, displays[0].logical);
        assert_eq!((whole.width, whole.height), (512, 256));
        assert!(plan_capture(&displays, &request(None, Some("com.example")), None).is_err());
        let window = LogicalRect {
            x: 1100.0,
            y: 100.0,
            width: 200.0,
            height: 100.0,
        };
        let app = plan_capture(&displays, &request(None, Some("com.example")), Some(window))
            .expect("plan");
        assert_eq!(app.display.display_id, 2);
        assert_eq!(
            app.native,
            PixelRect {
                x: 200,
                y: 200,
                width: 400,
                height: 200
            }
        );
        assert_eq!((app.width, app.height), (400, 200));
        let mut zero = request(Some(window), None);
        zero.max_edge_px = 0;
        assert!(plan_capture(&displays, &zero, None).is_err());
    }

    #[test]
    fn vision_tokens_scale_with_stored_pixels() {
        assert_eq!(estimate_vision_tokens(750, 1), 1);
        assert_eq!(estimate_vision_tokens(1024, 768), 1049);
        assert_eq!(estimate_vision_tokens(0, 0), 0);
    }
}
