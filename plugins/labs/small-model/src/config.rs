//! What a model says about its own shape.

use lattice_pack_sdk::{PackError, PackResult};
use serde::{Deserialize, Serialize};

const FAMILIES: [&str; 3] = ["llama", "mistral", "qwen2"];

fn eps() -> f32 {
    1e-5
}

fn theta() -> f32 {
    10_000.0
}

#[derive(Debug, Clone, Deserialize)]
struct Rope {
    #[serde(default = "theta")]
    rope_theta: f32,
    #[serde(default, alias = "type")]
    rope_type: Option<String>,
}

/// The part of `config.json` that this program uses.
#[derive(Debug, Clone, Deserialize)]
struct Written {
    model_type: String,
    vocab_size: usize,
    hidden_size: usize,
    intermediate_size: usize,
    num_hidden_layers: usize,
    num_attention_heads: usize,
    num_key_value_heads: Option<usize>,
    head_dim: Option<usize>,
    #[serde(default = "eps")]
    rms_norm_eps: f32,
    rope_theta: Option<f32>,
    rope_parameters: Option<Rope>,
    rope_scaling: Option<Rope>,
    #[serde(default)]
    tie_word_embeddings: bool,
    #[serde(default)]
    attention_bias: bool,
    #[serde(default)]
    mlp_bias: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub vocab: usize,
    pub width: usize,
    pub inner: usize,
    pub layers: usize,
    pub heads: usize,
    /// Key and value heads, each shared by some of the others.
    pub groups: usize,
    pub head: usize,
    pub eps: f32,
    pub theta: f32,
    /// The words come out through the same table that they go in through.
    pub tied: bool,
    /// Whether the projections to queries, keys and values add a constant.
    pub bias: bool,
}

impl Config {
    pub fn read(text: &[u8]) -> PackResult<Self> {
        let wrong = |text: String| PackError::invalid(text).at("/config");
        let read: Written = serde_json::from_slice(text)
            .map_err(|error| wrong(format!("the configuration is not usable: {error}")))?;
        if !FAMILIES.contains(&read.model_type.as_str()) {
            let known = FAMILIES.join(", ");
            let text = format!("`{}` is not one of {known}", read.model_type);
            return Err(PackError::unsupported(text).at("/config"));
        }
        let rope = read.rope_parameters.as_ref().or(read.rope_scaling.as_ref());
        let plain = rope.and_then(|rope| rope.rope_type.as_deref());
        if plain.is_some_and(|kind| kind != "default") || read.mlp_bias {
            let text = "this kind of positions or feed-forward layer is not supported";
            return Err(PackError::unsupported(text).at("/config"));
        }
        let llama_bias = read.model_type != "qwen2" && read.attention_bias;
        if llama_bias {
            let text = "a constant in the output projection is not supported";
            return Err(PackError::unsupported(text).at("/config"));
        }
        let heads = read.num_attention_heads.max(1);
        let config = Self {
            vocab: read.vocab_size,
            width: read.hidden_size,
            inner: read.intermediate_size,
            layers: read.num_hidden_layers,
            heads,
            groups: read.num_key_value_heads.unwrap_or(heads),
            head: read.head_dim.unwrap_or(read.hidden_size / heads),
            eps: read.rms_norm_eps,
            theta: read
                .rope_theta
                .or(read.rope_parameters.map(|rope| rope.rope_theta))
                .unwrap_or_else(theta),
            tied: read.tie_word_embeddings,
            bias: read.model_type == "qwen2",
        };
        config.check().map_err(|text| wrong(text.to_string()))?;
        Ok(config)
    }

    /// How many numbers a model of this shape has.
    pub fn numbers(&self) -> usize {
        let (all, shared) = (self.heads * self.head, 2 * self.groups * self.head);
        let layer = self.width * (2 * all + shared + 3 * self.inner + 2);
        self.vocab * self.width * (2 - usize::from(self.tied)) + self.layers * layer
    }

    fn check(&self) -> Result<(), &'static str> {
        let sizes = [self.vocab, self.width, self.inner, self.layers, self.head];
        if sizes.contains(&0) || sizes.iter().any(|size| *size > 1 << 20) || self.layers > 256 {
            return Err("a size in the configuration is out of range");
        }
        if self.groups == 0 || self.heads > 512 || !self.heads.is_multiple_of(self.groups) {
            return Err("the heads cannot be shared evenly");
        }
        if !self.head.is_multiple_of(2) {
            return Err("a head needs an even width");
        }
        Ok(())
    }
}
