use serde::{Deserialize, Serialize};

use crate::ids::HandleId;
use crate::tool::OutputHandle;
use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PixelPoint {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub fn contains(&self, point: LogicalPoint) -> bool {
        point.x >= self.x
            && point.y >= self.y
            && point.x < self.x + self.width
            && point.y < self.y + self.height
    }

    pub fn center(&self) -> LogicalPoint {
        LogicalPoint {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub display_id: u32,
    pub scale_factor: f64,
    pub logical: LogicalRect,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

impl DisplayInfo {
    pub fn to_pixels(&self, point: LogicalPoint) -> PixelPoint {
        PixelPoint {
            x: ((point.x - self.logical.x) * self.scale_factor).round() as i64,
            y: ((point.y - self.logical.y) * self.scale_factor).round() as i64,
        }
    }

    pub fn to_logical(&self, point: PixelPoint) -> LogicalPoint {
        let scale = if self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        };
        LogicalPoint {
            x: point.x as f64 / scale + self.logical.x,
            y: point.y as f64 / scale + self.logical.y,
        }
    }

    pub fn contains(&self, point: LogicalPoint) -> bool {
        self.logical.contains(point)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiElement {
    pub id: String,
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    pub frame: LogicalRect,
    pub enabled: bool,
    pub focused: bool,
    pub secure: bool,
    pub actions: Vec<String>,
    pub children: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub elements: Vec<UiElement>,
    pub display: DisplayInfo,
    pub captured_ms: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InspectRequest {
    pub app_bundle_id: Option<String>,
    pub max_elements: usize,
    pub max_depth: u32,
    pub roles: Vec<String>,
}

pub trait UiInspector: Send + Sync {
    fn inspect<'a>(&'a self, request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>>;
    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureRequest {
    pub region: Option<LogicalRect>,
    pub app_bundle_id: Option<String>,
    pub max_edge_px: u32,
    pub previous: Option<HandleId>,
    pub redact_secure: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureResult {
    pub handle: Option<OutputHandle>,
    pub region: LogicalRect,
    pub changed_regions: Vec<LogicalRect>,
    pub unchanged: bool,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub estimated_vision_tokens: u32,
}

pub trait ScreenCapturer: Send + Sync {
    fn capture<'a>(
        &'a self,
        request: CaptureRequest,
    ) -> BoxFuture<'a, HarnessResult<CaptureResult>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputEvent {
    Click {
        at: LogicalPoint,
        button: MouseButton,
        count: u8,
    },
    Move {
        to: LogicalPoint,
    },
    Drag {
        from: LogicalPoint,
        to: LogicalPoint,
    },
    Scroll {
        at: LogicalPoint,
        dx: i32,
        dy: i32,
    },
    Type {
        text: String,
    },
    Key {
        chord: Vec<String>,
    },
    AxAction {
        element_id: String,
        action: String,
    },
}

impl InputEvent {
    pub fn is_keyboard(&self) -> bool {
        matches!(self, InputEvent::Type { .. } | InputEvent::Key { .. })
    }

    pub fn text_len(&self) -> usize {
        match self {
            InputEvent::Type { text } => text.chars().count(),
            InputEvent::Key { chord } => chord.len(),
            _ => 0,
        }
    }
}

pub trait InputInjector: Send + Sync {
    fn inject<'a>(
        &'a self,
        event: InputEvent,
        display: DisplayInfo,
    ) -> BoxFuture<'a, HarnessResult<()>>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PostCondition {
    Unchecked,
    ElementExists { role: String, label: String },
    ElementValue { element_id: String, equals: String },
    WindowTitleContains { text: String },
    AppFrontmost { bundle_id: String },
    ScreenChanged { region: LogicalRect },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputerStep {
    pub index: u32,
    pub intent: String,
    pub event: InputEvent,
    pub post: PostCondition,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputerStepReport {
    pub index: u32,
    pub executed: bool,
    pub post_satisfied: bool,
    pub blocked: Option<String>,
    pub app_bundle_id: String,
    pub duration_ms: u64,
}

pub trait KillSwitch: Send + Sync {
    fn engaged(&self) -> bool;
    fn engage(&self, reason: &str);
    fn reset(&self);
}
