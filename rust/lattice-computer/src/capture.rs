use lattice_harness_api::computer::UiSnapshot;
use std::collections::VecDeque;
use std::fmt::Write as _;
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

const HISTORY: usize = 2;
const LIMIT: usize = 64 * 1024 * 1024;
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

pub fn sensitive_app(name: &str) -> bool {
    let key = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    key.is_empty()
        || key.starts_with("pid:")
        || [
            "1password",
            "agilebits",
            "bitwarden",
            "keepass",
            "lastpass",
            "dashlane",
            "password",
            "keychain",
            "securityagent",
            "authorizationhost",
            "loginwindow",
            "authenticator",
            "credential",
            "consent.exe",
            "logonui",
            "windowssecurity",
            "polkit",
            "gnomekeyring",
            "kwallet",
            "bank",
            "systempreferences",
            "systemsettings",
            "pinentry",
            "protonpass",
        ]
        .iter()
        .any(|term| key.contains(term))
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
        Ok(OutputHandle {
            id: HandleId::new(id.clone()),
            path: format!("memory://{id}"),
            bytes: bytes.len() as u64,
            sha256,
            media_type: "image/png".to_string(),
        })
    }
}

struct Stored {
    id: HandleId,
    region: LogicalRect,
    frame: Arc<Frame>,
}

pub struct RegionCapturer {
    source: Arc<dyn FrameSource>,
    inspector: Option<Arc<dyn UiInspector>>,
    store: CaptureStore,
    diff: DiffConfig,
    history: Arc<Mutex<VecDeque<Stored>>>,
    pending: Arc<tokio::sync::Semaphore>,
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
            pending: Arc::new(tokio::sync::Semaphore::new(1)),
            history: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    pub fn with_inspector(mut self, inspector: Arc<dyn UiInspector>) -> Self {
        self.inspector = Some(inspector);
        self
    }

    pub fn store(&self) -> &CaptureStore {
        &self.store
    }

    async fn bracket(&self, request: &CaptureRequest) -> HarnessResult<UiSnapshot> {
        let inspector = self.inspector.as_ref().ok_or_else(|| {
            HarnessError::unsupported("secure-element redaction without a UI inspector")
        })?;
        let mut snapshot = inspector
            .inspect(InspectRequest {
                app_bundle_id: request.app_bundle_id.clone(),
                max_elements: REDACT_ELEMENTS,
                max_depth: REDACT_DEPTH,
                roles: Vec::new(),
            })
            .await?;
        if snapshot.truncated
            || sensitive_app(&snapshot.app_bundle_id)
            || sensitive_app(&snapshot.app_name)
            || request
                .app_bundle_id
                .as_ref()
                .is_some_and(|id| id != &snapshot.app_bundle_id)
        {
            return Err(HarnessError::denied(
                "capture",
                "truncated AX tree, mismatched or sensitive application",
            ));
        }
        snapshot.captured_ms = 0;
        Ok(snapshot)
    }

    pub fn png(&self, id: &HandleId) -> HarnessResult<Vec<u8>> {
        let (_, frame) = self.baseline(id)?;
        png::encode(&frame)
    }

    async fn grab(
        &self,
        permit: Arc<tokio::sync::OwnedSemaphorePermit>,
        request: &CaptureRequest,
        inspected_app: String,
    ) -> HarnessResult<(GrabPlan, Frame)> {
        let history = self.history.clone();
        let source = self.source.clone();
        let request = request.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let displays = source.displays()?;
            let app_region = match (&request.region, &request.app_bundle_id) {
                (None, Some(bundle)) => Some(source.app_region(bundle)?),
                _ => None,
            };
            let mut plan = plan_capture(&displays, &request, app_region)?;
            plan.app_bundle_id = Some(inspected_app);
            if u64::from(plan.width) * u64::from(plan.height) > (LIMIT / 4) as u64 {
                return Err(HarnessError::invalid("capture exceeds RAM budget"));
            }
            let bytes = plan.width as usize * plan.height as usize * 4;
            {
                let mut ring = guard(&history);
                while ring.iter().map(|s| s.frame.rgba.capacity()).sum::<usize>() > LIMIT - bytes {
                    let Some(i) = ring
                        .iter()
                        .rposition(|s| Some(&s.id) != request.previous.as_ref())
                    else {
                        return Err(HarnessError::invalid(
                            "baseline and pending capture exceed RAM budget",
                        ));
                    };
                    ring.remove(i);
                }
            }
            let frame = source.grab(&plan)?;
            let frame = if (frame.width, frame.height) == (plan.width, plan.height) {
                frame
            } else {
                frame.resized(plan.width, plan.height)
            };
            Ok((plan, frame))
        })
        .await
        .map_err(|error| HarnessError::internal(format!("capture task failed: {error}")))?
    }

    fn baseline(&self, previous: &HandleId) -> HarnessResult<(LogicalRect, Arc<Frame>)> {
        guard(&self.history)
            .iter()
            .find(|stored| &stored.id == previous)
            .map(|stored| (stored.region, stored.frame.clone()))
            .ok_or_else(|| HarnessError::not_found(format!("capture baseline {previous}")))
    }

    fn remember(&self, id: HandleId, region: LogicalRect, frame: Frame) {
        let mut history = guard(&self.history);
        history.retain(|stored| stored.id != id);
        history.push_front(Stored {
            id,
            region,
            frame: Arc::new(frame),
        });
        while history
            .iter()
            .map(|s| s.frame.rgba.capacity())
            .sum::<usize>()
            > LIMIT
        {
            history.pop_back();
        }
        history.truncate(HISTORY);
    }

    async fn run(&self, request: CaptureRequest) -> HarnessResult<CaptureResult> {
        let permit = Arc::new(
            self.pending
                .clone()
                .try_acquire_owned()
                .map_err(|_| HarnessError::denied("capture", "capture already pending"))?,
        );
        let before = self.bracket(&request).await?;
        let (plan, mut frame) = self
            .grab(permit.clone(), &request, before.app_bundle_id.clone())
            .await?;
        if self.bracket(&request).await? != before || frame.rgba.capacity() > LIMIT {
            return Err(HarnessError::denied(
                "capture",
                "AX context changed or frame exceeded RAM budget",
            ));
        }
        for rect in before
            .elements
            .iter()
            .filter(|e| e.secure || e.role == "AXSecureTextField")
            .map(|e| e.frame)
        {
            if ![rect.x, rect.y, rect.width, rect.height]
                .iter()
                .all(|v| v.is_finite())
                || rect.width <= 0.
                || rect.height <= 0.
            {
                return Err(HarnessError::denied(
                    "capture",
                    "unresolved secure field bounds",
                ));
            }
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
        let (handle, frame) = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            store.store(&frame).map(|handle| (handle, frame))
        })
        .await
        .map_err(|error| HarnessError::internal(format!("capture store task failed: {error}")))??;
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
