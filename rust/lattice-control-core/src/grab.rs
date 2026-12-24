use lattice_harness_api::computer::{CaptureRequest, DisplayInfo, LogicalPoint, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::coords::{self, PixelRect};
use crate::frame::Frame;
use crate::screen::TextRegion;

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
    /// The newest pixels of a small region that is read many times in a row.
    fn glimpse(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        self.grab(plan)
    }
}

/// Recognizes the text in a frame, on this machine.
pub trait TextReader: Send + Sync + 'static {
    /// Reads `frame`, which shows `region` of window `window`.
    fn read(
        &self,
        frame: &Frame,
        region: LogicalRect,
        window: u64,
    ) -> HarnessResult<Vec<TextRegion>>;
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
