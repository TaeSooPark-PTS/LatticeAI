//! Runs the steps of a semantic macro against the window as it is now.
//!
//! The macro grants nothing. Each step goes through [`ComputerUseDriver`], so
//! policy, lease and the panel for consequential actions are asked in every
//! run as if the step had been thought of for the first time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_control_core::compact::Lookahead;
use lattice_control_core::protocol::ControlPort;
use lattice_control_core::semantic::{MacroAct, MacroStep, Resolution};
use lattice_control_core::{ScreenOutline, SeenElement};
use lattice_harness_api::computer::{ComputerStep, InputEvent, MouseButton, PostCondition};
use serde::Serialize;

use crate::computer::ComputerUseDriver;

const STEP_MS: u64 = 1_500;
/// How often a window is looked at for an element that is not there yet.
const LOOKS: u32 = 8;
const BETWEEN_LOOKS: Duration = Duration::from_millis(150);

/// What one step did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MacroStepReport {
    /// Counted from one.
    pub step: usize,
    pub role: String,
    pub label: String,
    /// Whether the element was found while an earlier step ran.
    pub looked_ahead: bool,
    pub duration_ms: u64,
}

/// What a whole run did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MacroReport {
    pub finished: bool,
    pub steps: Vec<MacroStepReport>,
    /// Why it ended early.
    pub stopped: Option<String>,
    /// How often the whole window had to be read.
    pub looks: u32,
}

/// Runs macros for one person.
pub struct MacroRunner {
    control: Arc<dyn ControlPort>,
    driver: ComputerUseDriver,
}

struct Run {
    since: Instant,
    ahead: Lookahead,
    looks: u32,
}

impl Run {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.since.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

fn press(element: &SeenElement) -> InputEvent {
    if element.can_be_pressed() {
        return InputEvent::AxAction {
            element_id: element.id.clone(),
            action: "AXPress".into(),
        };
    }
    InputEvent::Click {
        at: element.frame.center(),
        button: MouseButton::Left,
        count: 1,
    }
}

fn is_gone(reason: &str) -> bool {
    reason.contains("the chosen element is no longer there")
}

impl MacroRunner {
    pub fn new(control: Arc<dyn ControlPort>, driver: ComputerUseDriver) -> Self {
        Self { control, driver }
    }

    async fn outline(&self, run: &mut Run) -> Result<ScreenOutline, String> {
        run.looks += 1;
        self.control
            .outline()
            .await
            .map_err(|error| error.to_string())
    }

    /// Finds the element of `steps[at]` and, on the way, those of the next
    /// steps that are already in the window.
    async fn find(
        &self,
        run: &mut Run,
        steps: &[MacroStep],
        at: usize,
    ) -> Result<SeenElement, String> {
        let target = &steps[at].target;
        for look in 0..LOOKS {
            if look > 0 {
                tokio::time::sleep(BETWEEN_LOOKS).await;
            }
            let outline = self.outline(run).await?;
            match target.resolve(&outline) {
                Resolution::One(element) if element.enabled => {
                    run.ahead.prepare(steps, at, &outline, run.now_ms());
                    return Ok(element.clone());
                }
                Resolution::Several(found) => {
                    return Err(format!(
                        "{} elements are called {:?}, so none of them was chosen",
                        found.len(),
                        target.label
                    ));
                }
                Resolution::One(_) | Resolution::Missing => {}
            }
        }
        Err(format!(
            "{:?} is not in the window of {}",
            target.label, target.app
        ))
    }

    async fn inject(
        &self,
        at: usize,
        element: &SeenElement,
        event: InputEvent,
        post: PostCondition,
    ) -> Result<(), String> {
        let intent = format!("macro step {}: {}", at + 1, element.label);
        let watched = !matches!(post, PostCondition::Unchecked);
        let report = self
            .driver
            .execute_on(
                ComputerStep {
                    index: u32::try_from(at).unwrap_or(u32::MAX),
                    intent,
                    event,
                    post,
                    timeout_ms: STEP_MS,
                },
                Some(element.digest.clone()),
            )
            .await;
        match report.blocked {
            Some(reason) => Err(reason),
            None if !report.executed => Err("the step was not carried out".into()),
            None if watched && !report.post_satisfied => {
                Err("the step was done, but what should follow did not happen".into())
            }
            None => Ok(()),
        }
    }

    async fn act(&self, at: usize, step: &MacroStep, element: &SeenElement) -> Result<(), String> {
        let needs_focus = matches!(step.act, MacroAct::Write { .. } | MacroAct::Keys { .. });
        if needs_focus && !element.focused {
            let click = InputEvent::Click {
                at: element.frame.center(),
                button: MouseButton::Left,
                count: 1,
            };
            self.inject(at, element, click, PostCondition::Unchecked)
                .await?;
        }
        let event = match &step.act {
            MacroAct::Press => press(element),
            MacroAct::Write { text } => InputEvent::Type { text: text.clone() },
            MacroAct::Keys { chord } => InputEvent::Key {
                chord: chord.clone(),
            },
            MacroAct::Scroll { dx, dy } => InputEvent::Scroll {
                at: element.frame.center(),
                dx: *dx,
                dy: *dy,
            },
        };
        self.inject(at, element, event, step.post(element)).await
    }

    async fn one(&self, run: &mut Run, steps: &[MacroStep], at: usize) -> Result<bool, String> {
        if let Some(element) = run.ahead.take(at, run.now_ms()) {
            match self.act(at, &steps[at], &element).await {
                Err(reason) if is_gone(&reason) => run.ahead.discard(),
                done => return done.map(|()| true),
            }
        }
        let element = self.find(run, steps, at).await?;
        self.act(at, &steps[at], &element).await.map(|()| false)
    }

    /// Runs steps whose values are already filled in. The first one that does
    /// not work out ends the run, and nothing prepared is used after it.
    pub async fn run(&self, steps: &[MacroStep]) -> MacroReport {
        let mut run = Run {
            since: Instant::now(),
            ahead: Lookahead::default(),
            looks: 0,
        };
        let mut done = Vec::new();
        let mut stopped = None;
        for (at, step) in steps.iter().enumerate() {
            let started = Instant::now();
            match self.one(&mut run, steps, at).await {
                Ok(looked_ahead) => done.push(MacroStepReport {
                    step: at + 1,
                    role: step.target.role.clone(),
                    label: step.target.label.clone(),
                    looked_ahead,
                    duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                }),
                Err(reason) => {
                    run.ahead.discard();
                    stopped = Some(format!("step {}: {reason}", at + 1));
                    break;
                }
            }
        }
        MacroReport {
            finished: stopped.is_none(),
            steps: done,
            stopped,
            looks: run.looks,
        }
    }
}
