use lattice_harness_api::model::{ChatMessage, GenerationRequest, Role};

use super::worker::Completion;

#[derive(Debug, Clone, PartialEq)]
pub struct CompletionParts {
    pub context: String,
    pub message: String,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub prefix: String,
}

impl CompletionParts {
    pub fn from_request(request: &GenerationRequest) -> Self {
        let text_of = |role: Role, message: Option<&ChatMessage>| {
            message
                .filter(|message| message.role == role)
                .map(ChatMessage::joined_text)
                .unwrap_or_default()
        };
        let temperature = request.sampling.temperature;
        Self {
            context: text_of(Role::System, request.messages.first()),
            message: text_of(Role::User, request.messages.last()),
            max_tokens: request.sampling.max_tokens,
            temperature: temperature
                .to_string()
                .parse::<f64>()
                .unwrap_or(f64::from(temperature)),
            stop: request.sampling.stop.clone(),
            prefix: request.prefill.clone(),
        }
    }

    pub fn completion<'a>(
        &'a self,
        model_id: Option<&'a str>,
        stop: &'a [&'a str],
    ) -> Completion<'a> {
        Completion {
            model_id,
            message: &self.message,
            context: &self.context,
            max_tokens: self.max_tokens,
            temperature: self.temperature,
            stop,
            prefix: &self.prefix,
        }
    }

    pub fn stop_refs(&self) -> Vec<&str> {
        self.stop.iter().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests;
