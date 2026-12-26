use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};

use lattice_harness_api::computer::{
    CaptureRequest, CaptureResult, InspectRequest, LogicalRect, ScreenCapturer, UiInspector,
    UiSnapshot,
};
use lattice_harness_api::ids::HandleId;
use lattice_harness_api::tool::OutputHandle;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use sha2::{Digest, Sha256};

use crate::png;
use lattice_control_core::coords;
use lattice_control_core::frame::{self as roi_diff, DiffConfig, Frame};
use lattice_control_core::grab::{
    estimate_vision_tokens, plan_capture, sensitive_app, FrameSource, GrabPlan, TextReader,
};
use lattice_control_core::screen::{ScreenSlots, TextRegion, TextSource};

const HISTORY: usize = 2;
const LIMIT: usize = 64 * 1024 * 1024;
const GLIMPSE_EDGE_PX: u32 = 512;
const REDACT_ELEMENTS: usize = 600;
const REDACT_DEPTH: u32 = 24;
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// The texts of the accessibility tree that lie inside `region`.
fn texts_of(snapshot: &UiSnapshot, region: LogicalRect, window: u64) -> Vec<TextRegion> {
    let meets = |frame: LogicalRect| {
        frame.x < region.x + region.width
            && region.x < frame.x + frame.width
            && frame.y < region.y + region.height
            && region.y < frame.y + frame.height
    };
    snapshot
        .elements
        .iter()
        .filter_map(|element| {
            let secure = element.secure || element.role == "AXSecureTextField";
            let value = element.value.as_deref().unwrap_or_default().trim();
            let text = match (element.label.trim(), value) {
                ("", value) => value.to_string(),
                (label, "") => label.to_string(),
                (label, value) => format!("{label}: {value}"),
            };
            (secure || (!text.is_empty() && meets(element.frame))).then_some(TextRegion {
                text,
                frame: element.frame,
                window,
                source: TextSource::Accessibility,
                secure,
            })
        })
        .collect()
}

/// One look at the screen: the picture without its secrets, and its text.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub result: CaptureResult,
    pub slots: ScreenSlots,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in &digest[..] {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Names a frame that stays in memory.
fn describe(frame: &Frame) -> HarnessResult<OutputHandle> {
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

struct Stored {
    id: HandleId,
    region: LogicalRect,
    frame: Arc<Frame>,
}

pub struct RegionCapturer {
    source: Arc<dyn FrameSource>,
    inspector: Option<Arc<dyn UiInspector>>,
    reader: Option<Arc<dyn TextReader>>,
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
    pub fn new(source: Arc<dyn FrameSource>) -> Self {
        Self {
            source,
            inspector: None,
            reader: None,
            diff: DiffConfig::default(),
            pending: Arc::new(tokio::sync::Semaphore::new(1)),
            history: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    pub fn with_inspector(mut self, inspector: Arc<dyn UiInspector>) -> Self {
        self.inspector = Some(inspector);
        self
    }

    /// Also hides and reports text that is only visible as pixels.
    pub fn with_reader(mut self, reader: Arc<dyn TextReader>) -> Self {
        self.reader = Some(reader);
        self
    }

    async fn read(
        &self,
        frame: Frame,
        region: LogicalRect,
        window: u64,
    ) -> HarnessResult<(Frame, Vec<TextRegion>)> {
        let Some(reader) = self.reader.clone() else {
            return Ok((frame, Vec::new()));
        };
        tokio::task::spawn_blocking(move || {
            let found = reader.read(&frame, region, window)?;
            Ok((frame, found))
        })
        .await
        .map_err(|error| HarnessError::internal(format!("text recognition failed: {error}")))?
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

    /// Reads the pixels of `region` for comparison only. The frame is never
    /// stored, described or handed out.
    pub(crate) async fn glimpse(&self, region: LogicalRect) -> HarnessResult<Frame> {
        let source = self.source.clone();
        tokio::task::spawn_blocking(move || {
            let displays = source.displays()?;
            let request = CaptureRequest {
                region: Some(region),
                app_bundle_id: None,
                max_edge_px: GLIMPSE_EDGE_PX,
                previous: None,
                redact_secure: true,
            };
            source.glimpse(&plan_capture(&displays, &request, None)?)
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

    /// Captures what `request` names. `window` is the window it belongs to.
    pub async fn look(&self, request: CaptureRequest, window: u64) -> HarnessResult<Look> {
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
        let mut texts = texts_of(&before, plan.region, window);
        let (seen, recognized) = self.read(frame, plan.region, window).await?;
        texts.extend(recognized);
        let slots = ScreenSlots::scan(&texts);
        let frame = slots.mask(seen, plan.region).into_frame();
        let mut changed_regions = vec![plan.region];
        if let Some(previous) = &request.previous {
            let (region, baseline) = self.baseline(previous)?;
            if region == plan.region {
                let report = roi_diff::diff(&baseline, &frame, self.diff);
                if report.unchanged {
                    return Ok(Look {
                        result: CaptureResult {
                            handle: None,
                            region: plan.region,
                            changed_regions: Vec::new(),
                            unchanged: true,
                            pixel_width: frame.width,
                            pixel_height: frame.height,
                            estimated_vision_tokens: 0,
                        },
                        slots,
                    });
                }
                changed_regions = report
                    .changed_tiles
                    .into_iter()
                    .map(|tile| coords::logical_rect(plan.region, frame.width, frame.height, tile))
                    .collect();
            }
        }
        let (handle, frame) = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            describe(&frame).map(|handle| (handle, frame))
        })
        .await
        .map_err(|error| HarnessError::internal(format!("capture store task failed: {error}")))??;
        let (width, height) = (frame.width, frame.height);
        self.remember(handle.id.clone(), plan.region, frame);
        Ok(Look {
            result: CaptureResult {
                handle: Some(handle),
                region: plan.region,
                changed_regions,
                unchanged: false,
                pixel_width: width,
                pixel_height: height,
                estimated_vision_tokens: estimate_vision_tokens(width, height),
            },
            slots,
        })
    }
}

impl ScreenCapturer for RegionCapturer {
    fn capture<'a>(
        &'a self,
        request: CaptureRequest,
    ) -> BoxFuture<'a, HarnessResult<CaptureResult>> {
        Box::pin(async move { self.look(request, 0).await.map(|look| look.result) })
    }
}
