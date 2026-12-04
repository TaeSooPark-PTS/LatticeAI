use lattice_harness_api::model::{ChatMessage, GenerationRequest, Role, SamplingParams};

use super::remote::{ChatTurn, WireMessage};

pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

pub fn wire_temperature(value: f32) -> f64 {
    value.to_string().parse::<f64>().unwrap_or(f64::from(value))
}

pub fn explicit_sampling(params: &SamplingParams) -> Option<SamplingParams> {
    let implied = SamplingParams {
        temperature: params.temperature,
        max_tokens: params.max_tokens,
        stop: params.stop.clone(),
        ..SamplingParams::default()
    };
    (*params != implied).then(|| params.clone())
}

fn is_compact(messages: &[ChatMessage]) -> bool {
    let roles: Vec<Role> = messages.iter().map(|message| message.role).collect();
    matches!(roles.as_slice(), [Role::User] | [Role::System, Role::User])
}

pub fn chat_turn(request: &GenerationRequest) -> ChatTurn {
    let messages = &request.messages;
    let system = messages
        .first()
        .filter(|message| message.role == Role::System)
        .map(ChatMessage::joined_text)
        .unwrap_or_default();
    let message = messages
        .last()
        .filter(|message| message.role == Role::User)
        .map(ChatMessage::joined_text)
        .unwrap_or_default();
    let wire = if is_compact(messages) {
        Vec::new()
    } else {
        messages
            .iter()
            .map(|message| WireMessage {
                role: role_name(message.role).into(),
                content: message.joined_text(),
            })
            .collect()
    };
    ChatTurn {
        system,
        message,
        messages: wire,
        prefix: (!request.prefill.is_empty()).then(|| request.prefill.clone()),
        max_tokens: request.sampling.max_tokens,
        temperature: wire_temperature(request.sampling.temperature),
        stop: request.sampling.stop.clone(),
        sampling: explicit_sampling(&request.sampling),
    }
}
