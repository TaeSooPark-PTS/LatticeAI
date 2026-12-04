use serde_json::{Map, Value};

use super::prompt::ExecutorFrame;
use crate::kernel::state::AgentState;
use crate::kernel::transcript::{compact_transcript, summarize_older_step};
use crate::seam::worker::TurnMessage;

pub const LEGACY_AGENT_LAYOUT_ENV: &str = "LATTICEAI_LEGACY_AGENT_LAYOUT";
pub const NEXT_STEP: &str = "Execute the next step.";
pub const CHECKPOINT_TRIGGER_PERCENT: usize = 75;
pub const CHECKPOINT_TARGET_PERCENT: usize = 40;
const CHECKPOINT_HEADER: &str = "Earlier steps, summarized at a checkpoint:";
const ACTION_KEYS: [&str; 3] = ["thoughts", "action", "args"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecutorLayout {
    Legacy,
    #[default]
    Stable,
}

impl ExecutorLayout {
    pub fn from_flag(raw: Option<&str>) -> Self {
        if lattice_core::chat_layout::legacy_layout_requested(raw) {
            Self::Legacy
        } else {
            Self::Stable
        }
    }

    pub fn from_env() -> Self {
        Self::from_flag(std::env::var(LEGACY_AGENT_LAYOUT_ENV).ok().as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutorTurns {
    pub system: String,
    pub history: Vec<TurnMessage>,
    pub message: String,
    pub folded: usize,
    pub units: usize,
}

struct Unit {
    action: String,
    observation: String,
    summary: Vec<String>,
}

impl Unit {
    fn chars(&self) -> usize {
        self.action.len() + self.observation.len()
    }
}

pub fn is_action_step(step: &Value) -> bool {
    step.get("state").and_then(Value::as_str) == Some(AgentState::Executing.as_str())
        && step
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|action| !action.is_empty() && action != "parse_error")
}

fn compact(step: &Value, result_chars: usize) -> Value {
    compact_transcript(std::slice::from_ref(step), 1, result_chars)
        .into_iter()
        .next()
        .unwrap_or_default()
}

fn action_text(entry: &Value) -> String {
    let fields: Vec<String> = ACTION_KEYS
        .iter()
        .filter_map(|key| {
            let value = entry.get(*key).filter(|value| !value.is_null())?;
            Some(format!("{}:{value}", Value::from(*key)))
        })
        .collect();
    format!("{{{}}}", fields.join(","))
}

fn observation_text(entry: &Value) -> String {
    let rest: Map<String, Value> = entry
        .as_object()
        .map(|fields| {
            fields
                .iter()
                .filter(|(key, _)| key.as_str() != "state" && !ACTION_KEYS.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    format!("Observation: {}", Value::Object(rest))
}

fn note_text(entry: &Value) -> String {
    format!("Note: {entry}")
}

fn summary_line(step: &Value) -> String {
    format!("- {}", summarize_older_step(step))
}

fn summary_block(units: &[Unit]) -> String {
    if units.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = units
        .iter()
        .flat_map(|unit| unit.summary.iter().map(String::as_str))
        .collect();
    format!("\n\n{CHECKPOINT_HEADER}\n{}", lines.join("\n"))
}

pub fn checkpoint_fold(
    fixed: usize,
    unit_chars: &[usize],
    summary: &[usize],
    budget: usize,
) -> usize {
    let trigger = budget.saturating_mul(CHECKPOINT_TRIGGER_PERCENT) / 100;
    let target = budget.saturating_mul(CHECKPOINT_TARGET_PERCENT) / 100;
    let mut fold = 0usize;
    let mut summarized = 0usize;
    let mut active = 0usize;
    for (index, chars) in unit_chars.iter().enumerate() {
        active += chars;
        if fixed + summarized + active < trigger || index == fold {
            continue;
        }
        let newest = index;
        let minimum = (fold + (newest + 1 - fold) / 2).max(fold + 1);
        while fold < newest && (fold < minimum || fixed + summarized + active > target) {
            active -= unit_chars[fold];
            summarized += summary[fold];
            fold += 1;
        }
    }
    fold
}

pub fn stable_turns(
    frame: &ExecutorFrame,
    transcript: &[Value],
    result_chars: usize,
    budget_chars: usize,
) -> ExecutorTurns {
    let mut session = format!("{}{}", frame.session, frame.request)
        .trim_start()
        .to_string();
    let mut units: Vec<Unit> = Vec::new();
    for step in transcript {
        let entry = compact(step, result_chars);
        if is_action_step(step) {
            units.push(Unit {
                action: action_text(&entry),
                observation: observation_text(&entry),
                summary: vec![summary_line(step)],
            });
        } else if let Some(unit) = units.last_mut() {
            unit.observation.push_str("\n\n");
            unit.observation.push_str(&note_text(&entry));
            unit.summary.push(summary_line(step));
        } else {
            session.push_str("\n\n");
            session.push_str(&note_text(&entry));
        }
    }
    let fixed = frame.policy.len() + session.len();
    let unit_chars: Vec<usize> = units.iter().map(Unit::chars).collect();
    let summary: Vec<usize> = units
        .iter()
        .map(|unit| unit.summary.iter().map(|line| line.len() + 1).sum())
        .collect();
    let fold = checkpoint_fold(
        fixed + CHECKPOINT_HEADER.len() + 2,
        &unit_chars,
        &summary,
        budget_chars,
    );
    let (folded, active) = units.split_at(fold);
    session.push_str(&summary_block(folded));
    let tail = format!("{NEXT_STEP}{}{}", frame.written, frame.corrections);
    let Some((latest, earlier)) = active.split_last() else {
        return ExecutorTurns {
            system: frame.policy.clone(),
            history: Vec::new(),
            message: format!("{session}\n\n{tail}"),
            folded: fold,
            units: units.len(),
        };
    };
    let mut history = Vec::with_capacity(active.len() * 2 + 1);
    history.push(TurnMessage::user(session));
    for unit in earlier {
        history.push(TurnMessage::assistant(unit.action.clone()));
        history.push(TurnMessage::user(unit.observation.clone()));
    }
    history.push(TurnMessage::assistant(latest.action.clone()));
    ExecutorTurns {
        system: frame.policy.clone(),
        history,
        message: format!("{}\n\n{tail}", latest.observation),
        folded: fold,
        units: units.len(),
    }
}
