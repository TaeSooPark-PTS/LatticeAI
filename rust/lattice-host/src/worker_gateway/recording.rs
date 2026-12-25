//! Notes what the assistant does on the screen as steps that can be repeated.
//!
//! Only steps that went through the pointer of the application are noted, by the
//! name of what they acted on. What was typed becomes a parameter.

use std::sync::Mutex;

use lattice_base::runtime::lock;
use lattice_control_core::semantic::{
    MacroAct, MacroCheck, MacroError, MacroStep, Resolution, SemanticMacro, SemanticTarget,
    MAX_STEPS,
};
use lattice_control_core::{ScreenOutline, SeenElement};
use lattice_harness_api::computer::{InputEvent, MouseButton};
use serde::Serialize;

/// What a recording has so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub name: String,
    pub steps: usize,
    /// Why some of what was done is not part of it.
    pub skipped: Vec<String>,
}

struct Recording {
    owner: String,
    name: String,
    steps: Vec<MacroStep>,
    skipped: Vec<String>,
}

/// A step before it is done.
pub struct Planned {
    before: ScreenOutline,
    step: Result<(SemanticTarget, MacroAct), String>,
}

#[derive(Default)]
pub struct Recorder(Mutex<Option<Recording>>);

fn acted_on<'a>(outline: &'a ScreenOutline, event: &InputEvent) -> Option<&'a SeenElement> {
    match event {
        InputEvent::Click { at, .. } | InputEvent::Scroll { at, .. } => outline.at(*at),
        InputEvent::AxAction { element_id, .. } => outline
            .elements
            .iter()
            .find(|element| element.id == *element_id),
        InputEvent::Type { .. } | InputEvent::Key { .. } => {
            outline.elements.iter().find(|element| element.focused)
        }
        InputEvent::Drag { .. } | InputEvent::Move { .. } => None,
    }
}

fn act_of(event: &InputEvent) -> Result<MacroAct, &'static str> {
    Ok(match event {
        InputEvent::Click {
            button: MouseButton::Left,
            count: 1,
            ..
        } => MacroAct::Press,
        InputEvent::AxAction { action, .. } if action == "AXPress" => MacroAct::Press,
        InputEvent::Type { text } => MacroAct::Write { text: text.clone() },
        InputEvent::Key { chord } => MacroAct::Keys {
            chord: chord.clone(),
        },
        InputEvent::Scroll { dx, dy, .. } => MacroAct::Scroll { dx: *dx, dy: *dy },
        InputEvent::Click { .. } => return Err("only a single click can be repeated"),
        InputEvent::AxAction { .. } => return Err("only a press can be repeated"),
        InputEvent::Drag { .. } | InputEvent::Move { .. } => {
            return Err("a movement cannot be repeated by name")
        }
    })
}

fn plan(outline: &ScreenOutline, event: &InputEvent) -> Result<(SemanticTarget, MacroAct), String> {
    let act = act_of(event)?;
    let element = acted_on(outline, event).ok_or("no named element was there")?;
    let target = SemanticTarget::describe(outline, element)
        .ok_or("the element cannot be told from the others by its name")?;
    Ok((target, act))
}

/// What a person would notice after a step, from the clearest sign to the weakest.
fn noticed(before: &ScreenOutline, after: &ScreenOutline, act: &MacroAct) -> MacroCheck {
    if after.app != before.app {
        return MacroCheck::App {
            bundle_id: after.app.clone(),
        };
    }
    if !matches!(act, MacroAct::Press | MacroAct::Keys { .. }) {
        return MacroCheck::Changed;
    }
    if after.title != before.title && !after.title.trim().is_empty() {
        return MacroCheck::Title {
            contains: after.title.clone(),
        };
    }
    after
        .elements
        .iter()
        .filter_map(|element| SemanticTarget::describe(after, element))
        .find(|target| matches!(target.resolve(before), Resolution::Missing))
        .map_or(MacroCheck::Changed, |target| MacroCheck::Exists {
            role: target.role,
            label: target.label,
        })
}

impl Recorder {
    /// Begins to note what is done for `owner`.
    pub fn start(&self, owner: &str, name: &str) -> Result<(), String> {
        let mut slot = lock(&self.0);
        if slot.is_some() {
            return Err("something is being recorded already".into());
        }
        *slot = Some(Recording {
            owner: owner.into(),
            name: name.into(),
            steps: Vec::new(),
            skipped: Vec::new(),
        });
        Ok(())
    }

    pub fn progress(&self) -> Option<Progress> {
        lock(&self.0).as_ref().map(|recording| Progress {
            name: recording.name.clone(),
            steps: recording.steps.len(),
            skipped: recording.skipped.clone(),
        })
    }

    pub fn is_for(&self, owner: &str) -> bool {
        lock(&self.0)
            .as_ref()
            .is_some_and(|recording| recording.owner == owner)
    }

    /// Looks at what `event` is about to act on.
    pub fn plan(&self, before: Option<ScreenOutline>, event: &InputEvent) -> Option<Planned> {
        if matches!(event, InputEvent::Move { .. }) {
            return None;
        }
        let Some(before) = before else {
            self.skip("the window could not be read");
            return None;
        };
        let step = plan(&before, event);
        Some(Planned { before, step })
    }

    fn skip(&self, reason: &str) {
        if let Some(recording) = lock(&self.0).as_mut() {
            if recording.skipped.len() < MAX_STEPS {
                recording.skipped.push(reason.to_string());
            }
        }
    }

    /// Notes a step that was carried out.
    pub fn done(&self, planned: Planned, after: Option<&ScreenOutline>) {
        let Planned { before, step } = planned;
        let (target, act) = match step {
            Ok(step) => step,
            Err(reason) => return self.skip(&reason),
        };
        let check = after.map_or(MacroCheck::Changed, |after| noticed(&before, after, &act));
        let mut slot = lock(&self.0);
        let Some(recording) = slot.as_mut() else {
            return;
        };
        if let MacroAct::Write { text } = &act {
            let last = recording.steps.last_mut();
            if let Some(last) = last.filter(|last| last.target == target) {
                match &mut last.act {
                    MacroAct::Write { text: earlier } => {
                        earlier.push_str(text);
                        return;
                    }
                    // WHY: writing gives a field the focus itself, so the click before it is not needed.
                    MacroAct::Press => {
                        recording.steps.pop();
                    }
                    MacroAct::Keys { .. } | MacroAct::Scroll { .. } => {}
                }
            }
        }
        if recording.steps.len() < MAX_STEPS {
            recording.steps.push(MacroStep {
                target,
                act,
                after: check,
            });
        } else {
            drop(slot);
            self.skip("the recording is full");
        }
    }

    /// Ends the recording of `owner` and makes a macro of it.
    pub fn finish(&self, owner: &str) -> Option<(Result<SemanticMacro, MacroError>, Vec<String>)> {
        let recording = lock(&self.0).take_if(|recording| recording.owner == owner)?;
        Some((
            SemanticMacro::recorded(&recording.name, recording.steps),
            recording.skipped,
        ))
    }

    /// Ends the recording and forgets it.
    pub fn cancel(&self, owner: &str) -> bool {
        lock(&self.0)
            .take_if(|recording| recording.owner == owner)
            .is_some()
    }
}
