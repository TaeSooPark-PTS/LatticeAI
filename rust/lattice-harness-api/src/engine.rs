use serde::{Deserialize, Serialize};

use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    Mlx,
    LlamaCpp,
    Ort,
    Whisper,
    Pdfium,
}

impl EngineId {
    pub const ALL: [EngineId; 5] = [
        EngineId::Mlx,
        EngineId::LlamaCpp,
        EngineId::Ort,
        EngineId::Whisper,
        EngineId::Pdfium,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            EngineId::Mlx => "mlx",
            EngineId::LlamaCpp => "llama_cpp",
            EngineId::Ort => "ort",
            EngineId::Whisper => "whisper",
            EngineId::Pdfium => "pdfium",
        }
    }

    pub fn parse(raw: &str) -> Option<EngineId> {
        let normalized = raw.trim().to_ascii_lowercase().replace(['-', '.'], "_");
        match normalized.as_str() {
            "mlx" => Some(EngineId::Mlx),
            "llama_cpp" | "llamacpp" | "llama" => Some(EngineId::LlamaCpp),
            "ort" | "onnx" | "onnxruntime" => Some(EngineId::Ort),
            "whisper" | "whisper_rs" | "asr" => Some(EngineId::Whisper),
            "pdfium" | "pdf" => Some(EngineId::Pdfium),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineHosting {
    ExternalProcess,
    Embedded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    Unloaded,
    Starting,
    Loaded,
    Stopping,
    Failed,
    Unavailable,
}

impl EngineState {
    pub fn is_resident(self) -> bool {
        matches!(self, EngineState::Loaded | EngineState::Starting)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineCommand {
    On,
    Off,
}

impl EngineCommand {
    pub fn parse(raw: &str) -> Option<EngineCommand> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "on" | "start" | "load" => Some(EngineCommand::On),
            "off" | "stop" | "unload" => Some(EngineCommand::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineMemory {
    pub bytes: u64,
    pub estimated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStatus {
    pub engine: EngineId,
    pub hosting: EngineHosting,
    pub state: EngineState,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub memory: Option<EngineMemory>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    pub idle_shutdown: bool,
    pub controllable: bool,
}

impl EngineStatus {
    pub fn new(engine: EngineId, hosting: EngineHosting, state: EngineState) -> Self {
        Self {
            engine,
            hosting,
            state,
            pid: None,
            memory: None,
            model_id: None,
            detail: None,
            idle_shutdown: false,
            controllable: true,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_memory(mut self, bytes: u64, estimated: bool) -> Self {
        self.memory = Some(EngineMemory { bytes, estimated });
        self
    }

    pub fn with_pid(mut self, pid: Option<u32>) -> Self {
        self.pid = pid;
        self
    }

    pub fn with_model(mut self, model_id: Option<String>) -> Self {
        self.model_id = model_id;
        self
    }

    pub fn resident_bytes(&self) -> u64 {
        if self.state.is_resident() {
            self.memory.as_ref().map_or(0, |memory| memory.bytes)
        } else {
            0
        }
    }
}

pub trait Engine: Send + Sync {
    fn id(&self) -> EngineId;
    fn hosting(&self) -> EngineHosting;
    fn status(&self) -> BoxFuture<'_, EngineStatus>;
    fn on(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>>;
    fn off(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_ids_round_trip_through_their_slugs() {
        for engine in EngineId::ALL {
            assert_eq!(EngineId::parse(engine.slug()), Some(engine));
            let json = serde_json::to_value(engine).expect("json");
            assert_eq!(json, engine.slug());
        }
        assert_eq!(EngineId::parse("llama.cpp"), Some(EngineId::LlamaCpp));
        assert_eq!(EngineId::parse("whisper-rs"), Some(EngineId::Whisper));
        assert_eq!(EngineId::parse("tensorflow"), None);
    }

    #[test]
    fn commands_accept_their_synonyms() {
        assert_eq!(EngineCommand::parse(" ON "), Some(EngineCommand::On));
        assert_eq!(EngineCommand::parse("unload"), Some(EngineCommand::Off));
        assert_eq!(EngineCommand::parse("restart"), None);
    }

    #[test]
    fn only_resident_engines_report_memory() {
        let loaded = EngineStatus::new(
            EngineId::Whisper,
            EngineHosting::Embedded,
            EngineState::Loaded,
        )
        .with_memory(512, true);
        assert_eq!(loaded.resident_bytes(), 512);
        let unloaded = EngineStatus {
            state: EngineState::Unloaded,
            ..loaded.clone()
        };
        assert_eq!(unloaded.resident_bytes(), 0);
        let value = serde_json::to_value(&loaded).expect("json");
        assert_eq!(value["state"], "loaded");
        assert_eq!(value["hosting"], "embedded");
        assert_eq!(value["memory"]["estimated"], true);
    }
}
