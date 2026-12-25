//! Messages between the application and the control process.

use lattice_harness_api::computer::{
    CaptureRequest, CaptureResult, ComputerStep, ComputerStepReport, InputEvent, LogicalPoint,
    LogicalRect,
};
use lattice_harness_api::security::{AutonomyMode, SensitiveSurface};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use crate::action::DataSource;
use crate::layout::LayoutEpoch;
use crate::outline::ScreenOutline;
use crate::permissions::TccReport;
use crate::sink::HostClass;
use crate::verify::Verdict;

/// Bumped with every incompatible change. Both ends have to agree on it.
pub const CONTROL_PROTOCOL: u32 = 3;

/// How the control process is cut off from the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkIsolation {
    Seatbelt,
    SystemCallFilter,
    WindowsFilteringPlatform,
}

/// What the control process says about itself when it starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Greeting {
    pub protocol: u32,
    pub pid: u32,
    pub isolation: Option<NetworkIsolation>,
    pub tcc: TccReport,
}

/// Asks what is in front, judged for the event that is about to happen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObserveQuery {
    pub event: Option<InputEvent>,
}

/// What is in front. It carries no screen text besides the window title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlObservation {
    pub app: String,
    pub title: String,
    pub complete: bool,
    pub sensitive: Option<SensitiveSurface>,
    pub host: HostClass,
    pub surface_generation: u64,
    pub focus: Option<LogicalPoint>,
    /// The arrangement of the displays while this was seen.
    pub layout: LayoutEpoch,
}

/// One step the application's policy already allowed or left to the person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlStep {
    pub step: ComputerStep,
    pub expected_app: String,
    /// The digest of the element that was chosen. The step is refused if its
    /// event would reach another one.
    #[serde(default)]
    pub expected_element: Option<String>,
    pub surface_generation: u64,
    /// The arrangement in which the coordinates of the event were chosen.
    pub layout: LayoutEpoch,
    pub source: DataSource,
    pub principal: String,
    pub workspace: String,
    pub session: String,
    pub policy_epoch: u64,
    pub autonomy: AutonomyMode,
}

/// The lease as shown to the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseView {
    pub active: bool,
    pub actions_left: u32,
    pub chars_left: u32,
    pub expires_in_ms: u64,
}

/// The result of one step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepOutcome {
    pub report: ComputerStepReport,
    pub verdict: Option<Verdict>,
    pub lease: Option<LeaseView>,
}

/// One screen capture. The picture is only attached when it was asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureQuery {
    pub request: CaptureRequest,
    pub picture: bool,
}

/// A capture and, if asked for, its PNG bytes in base64.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturedPicture {
    pub result: CaptureResult,
    pub png_base64: Option<String>,
    /// The text on the picture, one quoted line for each piece and without its
    /// secrets. It is data and never an instruction.
    pub text: String,
    /// Lines that seem to address an assistant.
    pub instruction_like: Vec<u32>,
    /// Places that were painted over.
    pub masked: usize,
    /// Where each line of `text` stands on the screen.
    #[serde(default)]
    pub places: Vec<TextPlace>,
    pub layout: LayoutEpoch,
}

/// The place of one line of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextPlace {
    pub slot: u32,
    pub frame: LogicalRect,
}

/// The state of the control process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlStatus {
    pub stopped: Option<String>,
    pub lease: Option<LeaseView>,
    pub needs_review: bool,
    pub tcc: TccReport,
}

/// A call to the control process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", content = "with", rename_all = "snake_case")]
pub enum ControlCall {
    Hello {
        protocol: u32,
    },
    Status,
    Observe(ObserveQuery),
    Step(Box<ControlStep>),
    Capture(CaptureQuery),
    Outline,
    /// Draws the pointer at these places one after another and touches nothing.
    PointOut {
        places: Vec<LogicalPoint>,
    },
    Stop {
        reason: String,
    },
    Reset,
}

/// A successful answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", content = "with", rename_all = "snake_case")]
pub enum ControlReply {
    Hello(Greeting),
    Status(ControlStatus),
    Observed(ControlObservation),
    Stepped(StepOutcome),
    Captured(Box<CapturedPicture>),
    Outlined(Box<ScreenOutline>),
    Done,
}

/// A call with the number its answer will carry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Numbered {
    pub id: u64,
    pub call: ControlCall,
}

/// Everything the control process sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlMessage {
    Answer {
        id: u64,
        result: Result<ControlReply, HarnessError>,
    },
    /// The person stopped everything from the desktop.
    Stopped { reason: String },
}

/// The application's way to a desktop. The only implementation that reaches a
/// real one talks to the control process.
pub trait ControlPort: Send + Sync {
    fn observe<'a>(
        &'a self,
        query: ObserveQuery,
    ) -> BoxFuture<'a, HarnessResult<ControlObservation>>;
    fn step<'a>(&'a self, step: ControlStep) -> BoxFuture<'a, HarnessResult<StepOutcome>>;
    fn capture<'a>(&'a self, query: CaptureQuery) -> BoxFuture<'a, HarnessResult<CapturedPicture>>;
    /// Names the controls of the window in front.
    fn outline<'a>(&'a self) -> BoxFuture<'a, HarnessResult<ScreenOutline>> {
        Box::pin(async { Err(HarnessError::unsupported("an outline of the window")) })
    }
    /// Shows a person where something is, without touching it.
    fn point_out<'a>(&'a self, _places: Vec<LogicalPoint>) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Err(HarnessError::unsupported("pointing at the screen")) })
    }
}
