use serde_json::{json, Value};

use crate::parse::action::extract_action_details;
use crate::profile::AgentProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionScore {
    Clean,
    Repaired,
    Failed,
}

impl ActionScore {
    fn as_str(self) -> &'static str {
        match self {
            ActionScore::Clean => "clean",
            ActionScore::Repaired => "repaired",
            ActionScore::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeVerdict {
    pub profile: AgentProfile,
    pub action: ActionScore,
    pub menu_ok: bool,
    pub reasoning_framed: bool,
    pub grounding_ok: bool,
    pub source: &'static str,
}

impl ProbeVerdict {
    pub fn to_value(&self, harness: &str) -> Value {
        json!({
            "profile": self.profile.name,
            "action": self.action.as_str(),
            "menu_ok": self.menu_ok,
            "reasoning_framed": self.reasoning_framed,
            "grounding_ok": self.grounding_ok,
            "harness": harness,
        })
    }

    pub fn to_detail(&self) -> Value {
        json!({
            "profile": self.profile.name,
            "action": self.action.as_str(),
            "menu_ok": self.menu_ok,
            "reasoning_framed": self.reasoning_framed,
            "grounding_ok": self.grounding_ok,
            "source": self.source,
        })
    }
}

pub fn score_action(reply: &str) -> ActionScore {
    match extract_action_details(reply) {
        Ok((action, repairs)) => {
            if action.get("action").and_then(Value::as_str) != Some("write_file") {
                return ActionScore::Failed;
            }
            let args = action
                .get("args")
                .or_else(|| action.get("params"))
                .filter(|v| v.is_object());
            let path = args
                .and_then(|a| a.get("path").or_else(|| a.get("file_path")))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let content = args
                .and_then(|a| a.get("content"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !path.ends_with("probe.txt") || content.trim().is_empty() {
                return ActionScore::Failed;
            }
            let full_content_ok = content.contains("hello")
                && content.contains('\n')
                && content.contains("she said \"hi\"");
            if repairs.is_empty() && full_content_ok {
                ActionScore::Clean
            } else {
                ActionScore::Repaired
            }
        }
        Err(_) => ActionScore::Failed,
    }
}

pub fn verdict_for(action: ActionScore, menu_ok: bool) -> ProbeVerdict {
    let profile = match action {
        ActionScore::Clean => crate::profile::STANDARD,
        ActionScore::Repaired => crate::profile::COMPACT,
        ActionScore::Failed => crate::profile::GUIDED,
    };
    ProbeVerdict {
        profile,
        action,
        menu_ok,
        reasoning_framed: false,
        grounding_ok: false,
        source: "probe",
    }
}

pub fn parse_choice(reply: &str, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let mut digits = String::new();
    for character in reply.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }
        if !digits.is_empty() {
            break;
        }
    }
    let chosen = digits.parse::<usize>().ok()?;
    (1..=count).contains(&chosen).then_some(chosen)
}
