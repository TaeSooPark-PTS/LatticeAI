use serde::{Deserialize, Serialize};

use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Bm25,
    TextEmbed,
    ImageEmbed,
    Rerank,
    ImageCaption,
    ImageGeneration,
}

impl Modality {
    pub const ALL: [Modality; 6] = [
        Modality::Bm25,
        Modality::TextEmbed,
        Modality::ImageEmbed,
        Modality::Rerank,
        Modality::ImageCaption,
        Modality::ImageGeneration,
    ];

    pub fn is_search(self) -> bool {
        matches!(
            self,
            Modality::Bm25 | Modality::TextEmbed | Modality::ImageEmbed | Modality::Rerank
        )
    }

    pub fn slug(self) -> &'static str {
        match self {
            Modality::Bm25 => "bm25",
            Modality::TextEmbed => "text_embed",
            Modality::ImageEmbed => "image_embed",
            Modality::Rerank => "rerank",
            Modality::ImageCaption => "image_caption",
            Modality::ImageGeneration => "image_generation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModalityState {
    Ready,
    Installed,
    NotInstalled,
    Disabled,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModalityStatus {
    pub modality: Modality,
    pub state: ModalityState,
    pub search: bool,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub resident: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

impl ModalityStatus {
    pub fn new(modality: Modality, state: ModalityState) -> Self {
        Self {
            modality,
            state,
            search: modality.is_search(),
            model_id: None,
            provider: None,
            resident: false,
            detail: None,
        }
    }

    pub fn available(&self) -> bool {
        matches!(self.state, ModalityState::Ready | ModalityState::Installed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionRequest {
    pub image: Vec<u8>,
    #[serde(default)]
    pub max_tokens: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caption {
    pub text: String,
    pub model_id: String,
    pub tokens: usize,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageGenerationRequest {
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub steps: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedImage {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub steps: u32,
    pub model_id: String,
    pub provider: String,
}

pub trait ImageCaptioner: Send + Sync {
    fn model_id(&self) -> String;
    fn provider(&self) -> String;
    fn resident_mb(&self) -> u64;
    fn caption(&self, request: CaptionRequest) -> BoxFuture<'_, HarnessResult<Caption>>;
}

pub trait ImageGenerator: Send + Sync {
    fn model_id(&self) -> String;
    fn provider(&self) -> String;
    fn resident_mb(&self) -> u64;
    fn generate(
        &self,
        request: ImageGenerationRequest,
    ) -> BoxFuture<'_, HarnessResult<GeneratedImage>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_modalities_are_separate_from_caption_and_generation() {
        let search: Vec<Modality> = Modality::ALL
            .into_iter()
            .filter(|modality| modality.is_search())
            .collect();
        assert_eq!(
            search,
            vec![
                Modality::Bm25,
                Modality::TextEmbed,
                Modality::ImageEmbed,
                Modality::Rerank
            ]
        );
        assert!(!Modality::ImageCaption.is_search());
        assert!(!Modality::ImageGeneration.is_search());
        for modality in Modality::ALL {
            let json = serde_json::to_value(modality).expect("json");
            assert_eq!(json, modality.slug());
        }
    }

    #[test]
    fn status_reports_availability_and_search_membership() {
        let ready = ModalityStatus::new(Modality::ImageCaption, ModalityState::Ready);
        assert!(ready.available() && !ready.search);
        let missing = ModalityStatus::new(Modality::TextEmbed, ModalityState::NotInstalled);
        assert!(!missing.available() && missing.search);
        assert!(ModalityStatus::new(Modality::Rerank, ModalityState::Installed).available());
    }
}
