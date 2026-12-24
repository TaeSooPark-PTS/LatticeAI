use serde::{Deserialize, Serialize};

const LOCAL_ONNX_PROVIDERS: [&str; 4] = ["onnx", "onnx-caption", "onnx-image-gen", "onnx-vision"];

/// Where a model executes, which decides whether a prompt leaves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLocation {
    LocalOnly,
    LanMesh,
    CloudEgress,
}

impl ExecutionLocation {
    pub fn is_local(self) -> bool {
        self == Self::LocalOnly
    }

    /// Classifies a `provider:name` identifier for callers that carry no typed location.
    ///
    /// Only the exact providers of the in-process ONNX runtime are local. Every other
    /// identifier, including one that merely starts with `onnx`, counts as cloud egress.
    pub fn from_model_id(model: &str) -> Self {
        let Some((provider, name)) = model.split_once(':') else {
            return Self::CloudEgress;
        };
        let named = !name.is_empty()
            && !name.starts_with('/')
            && !name.contains("://")
            && !name.chars().any(|c| c.is_whitespace() || c.is_control());
        if named && LOCAL_ONNX_PROVIDERS.contains(&provider) {
            Self::LocalOnly
        } else {
            Self::CloudEgress
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_in_process_providers_are_local() {
        for model in [
            "onnx:embeddinggemma-2",
            "onnx-caption:vit",
            "onnx-image-gen:tiny",
            "onnx-vision:tiny:3",
        ] {
            assert!(
                ExecutionLocation::from_model_id(model).is_local(),
                "{model}"
            );
        }
        for model in [
            "onnx-cloud-evil",
            "onnx-cloud-evil:vit",
            "onnxruntime.evil.example:443",
            "onnx",
            "onnx:",
            "onnx://evil.example/model",
            "onnx:https://evil.example/model",
            " onnx:vit",
            "ONNX:vit",
            "onnx:vit\nopenai:gpt",
            "openai:dall-e",
            "",
        ] {
            assert_eq!(
                ExecutionLocation::from_model_id(model),
                ExecutionLocation::CloudEgress,
                "{model:?}"
            );
        }
    }
}
