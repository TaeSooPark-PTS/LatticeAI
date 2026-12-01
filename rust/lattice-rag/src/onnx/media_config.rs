use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

pub const MAX_CAPTION_TOKENS: usize = 64;
pub const MAX_GENERATION_SIZE: u32 = 1024;
pub const MAX_GENERATION_STEPS: u32 = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionConfig {
    pub decoder_start_token_id: u32,
    pub eos_token_id: u32,
    #[serde(default)]
    pub encoder_output: Option<String>,
    #[serde(default)]
    pub decoder_output: Option<String>,
}

impl CaptionConfig {
    pub fn validate(&self, max_length: usize) -> HarnessResult<()> {
        if max_length > MAX_CAPTION_TOKENS {
            return Err(HarnessError::invalid(format!(
                "caption models generate at most {MAX_CAPTION_TOKENS} tokens"
            )));
        }
        Ok(())
    }
}

fn default_latent_channels() -> usize {
    4
}

fn default_vae_scale_factor() -> u32 {
    8
}

fn default_size_multiple() -> u32 {
    64
}

fn default_vae_scaling() -> f32 {
    0.18215
}

fn default_steps() -> u32 {
    1
}

fn default_max_steps() -> u32 {
    4
}

fn default_size() -> u32 {
    512
}

fn default_pad_token_id() -> u32 {
    49_407
}

fn default_train_timesteps() -> u32 {
    1_000
}

fn default_beta_start() -> f32 {
    0.000_85
}

fn default_beta_end() -> f32 {
    0.012
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationConfig {
    #[serde(default = "default_latent_channels")]
    pub latent_channels: usize,
    #[serde(default = "default_vae_scale_factor")]
    pub vae_scale_factor: u32,
    #[serde(default = "default_size_multiple")]
    pub size_multiple: u32,
    #[serde(default = "default_vae_scaling")]
    pub vae_scaling: f32,
    #[serde(default = "default_steps")]
    pub default_steps: u32,
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
    #[serde(default = "default_size")]
    pub default_size: u32,
    #[serde(default = "default_size")]
    pub max_size: u32,
    #[serde(default)]
    pub guidance_scale: f32,
    #[serde(default = "default_pad_token_id")]
    pub pad_token_id: u32,
    #[serde(default = "default_train_timesteps")]
    pub train_timesteps: u32,
    #[serde(default = "default_beta_start")]
    pub beta_start: f32,
    #[serde(default = "default_beta_end")]
    pub beta_end: f32,
}

impl Eq for GenerationConfig {}

impl Default for GenerationConfig {
    fn default() -> Self {
        Self {
            latent_channels: default_latent_channels(),
            vae_scale_factor: default_vae_scale_factor(),
            size_multiple: default_size_multiple(),
            vae_scaling: default_vae_scaling(),
            default_steps: default_steps(),
            max_steps: default_max_steps(),
            default_size: default_size(),
            max_size: default_size(),
            guidance_scale: 0.0,
            pad_token_id: default_pad_token_id(),
            train_timesteps: default_train_timesteps(),
            beta_start: default_beta_start(),
            beta_end: default_beta_end(),
        }
    }
}

impl GenerationConfig {
    pub fn validate(&self) -> HarnessResult<()> {
        let invalid = |detail: &str| Err(HarnessError::invalid(detail.to_string()));
        if self.latent_channels == 0 || self.latent_channels > 16 {
            return invalid("latent_channels must be in 1..=16");
        }
        if !matches!(self.vae_scale_factor, 1 | 2 | 4 | 8 | 16) {
            return invalid("vae_scale_factor must be 1, 2, 4, 8 or 16");
        }
        if self.size_multiple == 0 || !self.size_multiple.is_multiple_of(self.vae_scale_factor) {
            return invalid("size_multiple must be a positive multiple of vae_scale_factor");
        }
        if self.max_size == 0
            || self.max_size > MAX_GENERATION_SIZE
            || self.default_size == 0
            || self.default_size > self.max_size
            || !self.default_size.is_multiple_of(self.size_multiple)
            || !self.max_size.is_multiple_of(self.size_multiple)
        {
            return invalid(
                "default_size and max_size must be multiples of size_multiple and at most 1024",
            );
        }
        if self.default_steps == 0
            || self.max_steps > MAX_GENERATION_STEPS
            || self.default_steps > self.max_steps
        {
            return invalid("steps must satisfy 1 <= default_steps <= max_steps <= 50");
        }
        let finite = [
            self.vae_scaling,
            self.guidance_scale,
            self.beta_start,
            self.beta_end,
        ]
        .iter()
        .all(|value| value.is_finite());
        if !finite
            || self.vae_scaling <= 0.0
            || self.guidance_scale < 0.0
            || self.beta_start <= 0.0
            || self.beta_end <= self.beta_start
            || self.beta_end >= 1.0
        {
            return invalid("generation scalars must be finite, positive and ordered");
        }
        if self.train_timesteps < 2 || self.train_timesteps > 10_000 {
            return invalid("train_timesteps must be in 2..=10000");
        }
        Ok(())
    }

    pub fn classifier_free(&self) -> bool {
        self.guidance_scale > 1.0
    }

    pub fn resolve_size(&self, requested: Option<u32>) -> HarnessResult<u32> {
        let size = requested.unwrap_or(self.default_size);
        if size == 0 || size > self.max_size || !size.is_multiple_of(self.size_multiple) {
            return Err(HarnessError::invalid(format!(
                "image size {size} must be a multiple of {} up to {}",
                self.size_multiple, self.max_size
            )));
        }
        Ok(size)
    }

    pub fn resolve_steps(&self, requested: Option<u32>) -> HarnessResult<u32> {
        let steps = requested.unwrap_or(self.default_steps);
        if steps == 0 || steps > self.max_steps {
            return Err(HarnessError::invalid(format!(
                "steps must be in 1..={}",
                self.max_steps
            )));
        }
        Ok(steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_describe_a_one_step_turbo_pipeline() {
        let config = GenerationConfig::default();
        config.validate().expect("defaults validate");
        assert!(!config.classifier_free());
        assert_eq!(config.resolve_size(None).expect("size"), 512);
        assert_eq!(config.resolve_steps(None).expect("steps"), 1);
        assert!(config.resolve_size(Some(500)).is_err());
        assert!(config.resolve_size(Some(1024)).is_err());
        assert!(config.resolve_steps(Some(5)).is_err());
        assert!(config.resolve_steps(Some(0)).is_err());
    }

    #[test]
    fn invalid_configs_are_refused() {
        let base = GenerationConfig::default();
        let cases = [
            GenerationConfig {
                latent_channels: 0,
                ..base.clone()
            },
            GenerationConfig {
                vae_scale_factor: 3,
                ..base.clone()
            },
            GenerationConfig {
                size_multiple: 12,
                ..base.clone()
            },
            GenerationConfig {
                max_size: 2048,
                ..base.clone()
            },
            GenerationConfig {
                default_steps: 9,
                ..base.clone()
            },
            GenerationConfig {
                beta_end: 0.0001,
                ..base.clone()
            },
            GenerationConfig {
                vae_scaling: f32::NAN,
                ..base.clone()
            },
            GenerationConfig {
                train_timesteps: 1,
                ..base.clone()
            },
        ];
        for case in cases {
            assert!(case.validate().is_err(), "{case:?}");
        }
        let caption = CaptionConfig {
            decoder_start_token_id: 1,
            eos_token_id: 2,
            encoder_output: None,
            decoder_output: None,
        };
        assert!(caption.validate(16).is_ok());
        assert!(caption.validate(65).is_err());
    }
}
