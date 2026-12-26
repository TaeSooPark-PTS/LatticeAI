//! Watching the result of an action.

use std::time::Duration;

use lattice_control_core::coords;
use lattice_control_core::delta::{DeltaGate, Region, Thresholds};
use lattice_control_core::frame::{Frame, LumaChroma};
use lattice_control_core::verify::{Observation, PostVerifier, Verdict, BURST_FRAME_MS};
use lattice_harness_api::computer::{
    InspectRequest, LogicalPoint, LogicalRect, PostCondition, UiInspector,
};

use super::session::{INSPECT_DEPTH, INSPECT_ELEMENTS};
use crate::capture::RegionCapturer;

const TARGET_HALF: f64 = 96.0;

/// The part of the screen whose change matters for this action.
pub fn region_of(
    post: &PostCondition,
    element: Option<LogicalRect>,
    points: &[LogicalPoint],
    display: LogicalRect,
) -> Option<LogicalRect> {
    if let PostCondition::ScreenChanged { region } = post {
        return Some(*region);
    }
    let wanted = element.or_else(|| {
        points.last().map(|at| LogicalRect {
            x: at.x - TARGET_HALF,
            y: at.y - TARGET_HALF,
            width: TARGET_HALF * 2.0,
            height: TARGET_HALF * 2.0,
        })
    })?;
    let left = wanted.x.max(display.x);
    let top = wanted.y.max(display.y);
    let right = (wanted.x + wanted.width).min(display.x + display.width);
    let bottom = (wanted.y + wanted.height).min(display.y + display.height);
    (right > left && bottom > top).then_some(LogicalRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

/// Frames of one region against the state before the action.
pub struct Burst<'a> {
    capturer: &'a RegionCapturer,
    region: LogicalRect,
    target: Vec<LogicalRect>,
    gate: DeltaGate,
}

impl<'a> Burst<'a> {
    /// Takes the frame before the action.
    pub async fn start(
        capturer: &'a RegionCapturer,
        region: LogicalRect,
        target: Vec<LogicalRect>,
    ) -> Option<Self> {
        let frame = capturer.glimpse(region).await.ok()?;
        let mut burst = Self {
            capturer,
            region,
            target,
            gate: DeltaGate::new(Thresholds::default()),
        };
        let planes = LumaChroma::from(&frame);
        burst.gate.sent(&planes.planes().ok()?);
        Some(burst)
    }

    fn protected(&self, frame: &Frame) -> Vec<Region> {
        self.target
            .iter()
            .filter_map(|rect| coords::frame_rect(self.region, frame.width, frame.height, *rect))
            .map(|rect| Region {
                x: rect.x.max(0) as usize,
                y: rect.y.max(0) as usize,
                width: rect.width as usize,
                height: rect.height as usize,
            })
            .collect()
    }

    async fn changed(&mut self, now_ms: u64) -> Option<bool> {
        let frame = self.capturer.glimpse(self.region).await.ok()?;
        let protected = self.protected(&frame);
        let planes = LumaChroma::from(&frame);
        let delta = self
            .gate
            .observe(&planes.planes().ok()?, None, &protected, now_ms);
        Some(!delta.changed.is_empty())
    }
}

async fn expectation(inspector: &dyn UiInspector, post: &PostCondition) -> Option<bool> {
    let request = |max_elements, roles| InspectRequest {
        app_bundle_id: None,
        max_elements,
        max_depth: INSPECT_DEPTH,
        roles,
    };
    match post {
        PostCondition::Unchecked | PostCondition::ScreenChanged { .. } => None,
        PostCondition::ElementValue { element_id, equals } => {
            let focused = inspector.focused_element().await.ok().flatten();
            Some(focused.is_some_and(|e| {
                !e.secure && e.id == *element_id && e.value.as_ref() == Some(equals)
            }))
        }
        PostCondition::ElementExists { role, label } => {
            let snapshot = inspector
                .inspect(request(INSPECT_ELEMENTS, vec![role.clone()]))
                .await
                .ok()?;
            Some(
                snapshot
                    .elements
                    .iter()
                    .any(|e| &e.role == role && e.label.contains(label.as_str())),
            )
        }
        PostCondition::WindowTitleContains { text } => {
            let snapshot = inspector.inspect(request(1, Vec::new())).await.ok()?;
            Some(snapshot.window_title.contains(text.as_str()))
        }
        PostCondition::AppFrontmost { bundle_id } => {
            let snapshot = inspector.inspect(request(1, Vec::new())).await.ok()?;
            Some(&snapshot.app_bundle_id == bundle_id)
        }
    }
}

/// What came of an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub verdict: Verdict,
    pub post_satisfied: bool,
}

/// Reads the expected state first and then again whenever the target region
/// changes, for at most 300 ms. A change of pixels alone is ambiguous.
pub async fn watch(
    inspector: &dyn UiInspector,
    post: &PostCondition,
    mut burst: Option<Burst<'_>>,
    now_ms: &(dyn Fn() -> u64 + Send + Sync),
    stopped: &(dyn Fn() -> bool + Send + Sync),
) -> Seen {
    let mut verifier = PostVerifier::new(now_ms(), false);
    let screen_only = matches!(post, PostCondition::ScreenChanged { .. });
    let mut read = !matches!(post, PostCondition::Unchecked) && !screen_only;
    let readable = read;
    while !stopped() {
        if read {
            if let Some(met) = expectation(inspector, post).await {
                if let Some(verdict) = verifier.observe(Observation::Accessibility {
                    expectation_met: met,
                }) {
                    return Seen {
                        verdict,
                        post_satisfied: verdict == Verdict::Verified,
                    };
                }
            }
        }
        let changed = match burst.as_mut() {
            Some(burst) => burst.changed(now_ms()).await,
            None => None,
        };
        if let Some(changed) = changed {
            let _undecided = verifier.observe(Observation::Region { changed });
            if changed && !readable {
                break;
            }
        }
        if !verifier.is_open(now_ms()) {
            break;
        }
        read = readable && changed != Some(false);
        tokio::time::sleep(Duration::from_millis(BURST_FRAME_MS)).await;
    }
    if readable && !stopped() && expectation(inspector, post).await == Some(true) {
        return Seen {
            verdict: Verdict::Verified,
            post_satisfied: true,
        };
    }
    let verdict = verifier.close();
    Seen {
        verdict,
        post_satisfied: screen_only && verdict == Verdict::Ambiguous,
    }
}
