use lattice_harness_api::model::SamplingParams;

use super::prompt::{normalize_branding, system_for};
use super::remote::WireMessage;
use super::Asker;

#[derive(Debug, Clone, PartialEq)]
pub struct Generation {
    pub model_id: Option<String>,
    pub message: String,
    pub context: Option<String>,
    pub messages: Vec<WireMessage>,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub prefix: Option<String>,
    pub image_data: Option<String>,
    pub cite_sources: bool,
    pub document: bool,
    pub sampling: Option<SamplingParams>,
    pub context_in_turn: bool,
    pub asker: Option<Asker>,
    /// A GBNF grammar the answer has to follow, for engines that can hold a model to one.
    /// The others answer freely, so whoever asks still has to read the answer strictly.
    pub grammar: Option<String>,
}

impl Generation {
    pub fn chat(message: impl Into<String>) -> Self {
        Self {
            model_id: None,
            message: message.into(),
            context: None,
            messages: Vec::new(),
            max_tokens: 4096,
            temperature: 0.2,
            stop: Vec::new(),
            prefix: None,
            image_data: None,
            cite_sources: true,
            document: false,
            sampling: None,
            context_in_turn: false,
            asker: None,
            grammar: None,
        }
    }

    pub(super) fn system(&self) -> String {
        if self.document {
            self.context.clone().unwrap_or_default()
        } else if self.context_in_turn {
            lattice_base::chat_layout::turn_system(self.cite_sources)
        } else {
            system_for(self.context.as_deref(), self.cite_sources)
        }
    }

    pub fn request_messages(&self) -> Vec<WireMessage> {
        let messages = self.wire_messages();
        if !messages.is_empty() {
            return messages;
        }
        vec![
            WireMessage {
                role: "system".into(),
                content: self.system(),
            },
            WireMessage {
                role: "user".into(),
                content: self.user_turn(),
            },
        ]
    }

    pub(super) fn wire_messages(&self) -> Vec<WireMessage> {
        if !self.context_in_turn || self.document {
            return self.messages.clone();
        }
        let history: Vec<WireMessage> = self
            .messages
            .iter()
            .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
            .cloned()
            .collect();
        if history.is_empty() {
            return Vec::new();
        }
        let mut messages = Vec::with_capacity(history.len() + 2);
        messages.push(WireMessage {
            role: "system".into(),
            content: self.system(),
        });
        messages.extend(history);
        messages.push(WireMessage {
            role: "user".into(),
            content: self.user_turn(),
        });
        messages
    }

    pub(super) fn user_turn(&self) -> String {
        if self.context_in_turn && !self.document {
            let context = normalize_branding(self.context.as_deref());
            lattice_base::chat_layout::compose_turn(&context, &self.message)
        } else {
            self.message.clone()
        }
    }

    pub(super) fn stops(&self) -> Vec<String> {
        self.stop
            .iter()
            .filter(|stop| !stop.is_empty())
            .cloned()
            .collect()
    }
}

impl From<&Generation> for lattice_harness_api::exec::InferenceRequest {
    fn from(value: &Generation) -> Self {
        use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
        use lattice_harness_api::ids::ModelId;
        use lattice_harness_api::model::{
            ChatMessage, Role, SamplingIntent, SamplingParams, TaskClass,
        };

        let segment = |category, stability, role, text: String| PromptSegment {
            category,
            stability,
            message: ChatMessage::text(role, text),
        };
        let wire = value.wire_messages();
        let segments = if wire.is_empty() {
            vec![
                segment(
                    ContextCategory::SystemPolicy,
                    Stability::Static,
                    Role::System,
                    value.system(),
                ),
                segment(
                    ContextCategory::UserTurn,
                    Stability::Turn,
                    Role::User,
                    value.user_turn(),
                ),
            ]
        } else {
            let last = wire.len() - 1;
            wire.into_iter()
                .enumerate()
                .map(|(index, message)| {
                    let role = match message.role.as_str() {
                        "system" => Role::System,
                        "assistant" => Role::Assistant,
                        "tool" => Role::Tool,
                        _ => Role::User,
                    };
                    let (category, stability) = match role {
                        Role::System if index == 0 => {
                            (ContextCategory::SystemPolicy, Stability::Static)
                        }
                        Role::User if index == last => (ContextCategory::UserTurn, Stability::Turn),
                        _ => (ContextCategory::History, Stability::History),
                    };
                    segment(category, stability, role, message.content)
                })
                .collect()
        };
        let task = if value.cite_sources {
            TaskClass::GroundedAnswer
        } else {
            TaskClass::Chat
        };
        let stops = value.stops();
        let sampling = match &value.sampling {
            Some(params) => SamplingParams {
                temperature: value.temperature as f32,
                max_tokens: value.max_tokens,
                stop: stops.clone(),
                ..params.clone()
            },
            None => SamplingParams {
                temperature: value.temperature as f32,
                max_tokens: value.max_tokens,
                stop: stops.clone(),
                ..SamplingParams::default()
            },
        };
        let mut req = Self::new(task, segments);
        req.model = value
            .model_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(ModelId::new);
        req.max_tokens = value.max_tokens;
        req.stop = stops;
        req.prefill = value.prefix.clone().unwrap_or_default();
        req.sampling = SamplingIntent::Override(sampling);
        if let Some(grammar) = &value.grammar {
            req.constraint = lattice_harness_api::model::Constraint::Gbnf {
                grammar: grammar.clone(),
            };
        }
        req
    }
}
