use lattice_harness_api::RecommendedModel;

use super::manifest::{
    ImagePreprocess, ModelKind, ResizeMode, DECODER_FILE, MODEL_FILE, TEXT_ENCODER_FILE,
    TEXT_MODEL_FILE, TOKENIZER_FILE, UNET_FILE, VAE_DECODER_FILE,
};
use super::media_config::{CaptionConfig, GenerationConfig};
use super::setup::{ModelSpec, SetupFile};
use super::Pooling;

pub const HF: &str = "https://huggingface.co";

struct Pin {
    path: &'static str,
    remote: &'static str,
    sha256: &'static str,
    size: u64,
}

struct Entry {
    id: &'static str,
    title: &'static str,
    kind: ModelKind,
    repo: &'static str,
    revision: &'static str,
    license: &'static str,
    pins: &'static [Pin],
}

const MINILM: &[Pin] = &[
    Pin {
        path: MODEL_FILE,
        remote: "onnx/model_quantized.onnx",
        sha256: "afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1",
        size: 22_972_370,
    },
    Pin {
        path: TOKENIZER_FILE,
        remote: "tokenizer.json",
        sha256: "da0e79933b9ed51798a3ae27893d3c5fa4a201126cef75586296df9b4d2c62a0",
        size: 711_661,
    },
];

const MARCO: &[Pin] = &[
    Pin {
        path: MODEL_FILE,
        remote: "onnx/model_quantized.onnx",
        sha256: "e9d8ebf845c413e981c175bfe49a3bfa9b3dcce2a3ba54875ee5df5a58639fbe",
        size: 23_143_499,
    },
    Pin {
        path: TOKENIZER_FILE,
        remote: "tokenizer.json",
        sha256: "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
        size: 711_396,
    },
];

const CLIP_B32: &[Pin] = &[
    Pin {
        path: MODEL_FILE,
        remote: "onnx/vision_model_quantized.onnx",
        sha256: "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299",
        size: 89_117_001,
    },
    Pin {
        path: TEXT_MODEL_FILE,
        remote: "onnx/text_model_quantized.onnx",
        sha256: "73baab855d406190da9faa498cfedf65f15cf309f4cc7385b7b032e6d08e5c3a",
        size: 64_504_507,
    },
    Pin {
        path: TOKENIZER_FILE,
        remote: "tokenizer.json",
        sha256: "f7f3b7af117d467b58374797691a6438d3e6b9e9cef800dfd5dced7f697a90cd",
        size: 2_224_119,
    },
];

const VIT_GPT2: &[Pin] = &[
    Pin {
        path: MODEL_FILE,
        remote: "onnx/encoder_model_quantized.onnx",
        sha256: "6f6e2e27c11303cf533682184543333e7ecb930a734197a0272a1e408aba2766",
        size: 87_453_213,
    },
    Pin {
        path: DECODER_FILE,
        remote: "onnx/decoder_model_quantized.onnx",
        sha256: "4cd3a527b1acd9893dec2ef8f02b5e759c0365e365976a2f44313c6095a8a256",
        size: 156_278_186,
    },
    Pin {
        path: TOKENIZER_FILE,
        remote: "tokenizer.json",
        sha256: "6e785cd4f004c9291dadeba7d8d1c2871318d368a1cfcd416c0571dcd8f11413",
        size: 2_107_928,
    },
];

const SD_TURBO: &[Pin] = &[
    Pin {
        path: TEXT_ENCODER_FILE,
        remote: "text_encoder/model.onnx",
        sha256: "c7f718699089ca97e03a72a65438a80e7c9776e539ef9a538503adc4a33806ea",
        size: 1_362_223_691,
    },
    Pin {
        path: UNET_FILE,
        remote: "unet/model.onnx",
        sha256: "a1aa221a46f1a41590e49e9450eb95399f8caa9f00b71162e4a248389d9c6143",
        size: 1_196_219,
    },
    Pin {
        path: "weights.pb",
        remote: "unet/weights.pb",
        sha256: "dd5d901b11325bb5417f2a04d5510987a4ae14c284e0946d6b47dfc3f8daad2e",
        size: 3_463_642_880,
    },
    Pin {
        path: VAE_DECODER_FILE,
        remote: "vae_decoder/model.onnx",
        sha256: "fb295c32defd35bc21416d60b2100e676d921cec3c88028d343a258e88fdb834",
        size: 198_078_023,
    },
];

const CLIP_L14_TOKENIZER: Pin = Pin {
    path: TOKENIZER_FILE,
    remote: "https://huggingface.co/openai/clip-vit-large-patch14/resolve/32bd64288804d66eefd0ccbe215aa642df71cc41/tokenizer.json",
    sha256: "a83e0809aa4c3af7208b2df632a7a69668c6d48775b3c3fe4e1b1199d1f8b8f4",
    size: 2_224_003,
};

const ENTRIES: &[Entry] = &[
    Entry {
        id: "all-minilm-l6-v2-q8",
        title: "all-MiniLM-L6-v2 (quantized)",
        kind: ModelKind::Embedding,
        repo: "Xenova/all-MiniLM-L6-v2",
        revision: "751bff37182d3f1213fa05d7196b954e230abad9",
        license: "Apache-2.0",
        pins: MINILM,
    },
    Entry {
        id: "ms-marco-minilm-l6-v2-q8",
        title: "ms-marco-MiniLM-L-6-v2 (quantized)",
        kind: ModelKind::Reranker,
        repo: "Xenova/ms-marco-MiniLM-L-6-v2",
        revision: "a09144355adeed5f58c8ed011d209bf8ee5a1fec",
        license: "Apache-2.0",
        pins: MARCO,
    },
    Entry {
        id: "clip-vit-base-patch32-q8",
        title: "CLIP ViT-B/32 (quantized)",
        kind: ModelKind::Vision,
        repo: "Xenova/clip-vit-base-patch32",
        revision: "6b7c523703ae26e39be4b03774966f8571c7f523",
        license: "MIT",
        pins: CLIP_B32,
    },
    Entry {
        id: "vit-gpt2-image-captioning-q8",
        title: "ViT-GPT2 image captioning (quantized)",
        kind: ModelKind::Caption,
        repo: "Xenova/vit-gpt2-image-captioning",
        revision: "077550ae0729f9af280c9d885ea9b0380fc8e815",
        license: "Apache-2.0",
        pins: VIT_GPT2,
    },
    Entry {
        id: "sd-turbo",
        title: "SD-Turbo (512 px, 1-4 steps)",
        kind: ModelKind::ImageGen,
        repo: "julienkay/sd-turbo",
        revision: "9bde838da6288387237b8bb4238ad39e0bb73677",
        license: "Stability AI Community License",
        pins: SD_TURBO,
    },
];

pub fn size_hint(bytes: u64) -> String {
    let megabytes = bytes as f64 / (1024.0 * 1024.0);
    if megabytes >= 1024.0 {
        format!("{:.1} GB", megabytes / 1024.0)
    } else {
        format!("{:.0} MB", megabytes.max(1.0))
    }
}

fn pin_url(entry: &Entry, pin: &Pin) -> String {
    if pin.remote.starts_with("https://") {
        return pin.remote.to_string();
    }
    format!(
        "{HF}/{}/resolve/{}/{}",
        entry.repo, entry.revision, pin.remote
    )
}

fn pins(entry: &Entry) -> Vec<&Pin> {
    let mut all: Vec<&Pin> = entry.pins.iter().collect();
    if entry.kind == ModelKind::ImageGen {
        all.push(&CLIP_L14_TOKENIZER);
    }
    all
}

fn bytes(entry: &Entry) -> u64 {
    pins(entry).iter().map(|pin| pin.size).sum()
}

fn spec(entry: &Entry) -> ModelSpec {
    let mut spec = ModelSpec {
        name: entry.id.to_string(),
        kind: entry.kind,
        dimensions: 0,
        max_length: 256,
        pooling: Pooling::Mean,
        query_prefix: String::new(),
        document_prefix: String::new(),
        output: None,
        text_output: None,
        image: None,
        caption: None,
        generation: None,
        files: pins(entry)
            .into_iter()
            .map(|pin| SetupFile {
                path: pin.path.to_string(),
                url: pin_url(entry, pin),
                sha256: pin.sha256.to_string(),
                size: Some(pin.size),
            })
            .collect(),
    };
    match entry.kind {
        ModelKind::Embedding => {
            spec.dimensions = 384;
            spec.output = Some("last_hidden_state".into());
        }
        ModelKind::Reranker => {
            spec.max_length = 512;
            spec.output = Some("logits".into());
        }
        ModelKind::Vision => {
            spec.dimensions = 512;
            spec.max_length = 77;
            spec.pooling = Pooling::Pooled;
            spec.output = Some("image_embeds".into());
            spec.text_output = Some("text_embeds".into());
            spec.image = Some(ImagePreprocess::clip());
        }
        ModelKind::Caption => {
            spec.max_length = 20;
            spec.image = Some(ImagePreprocess {
                resize: ResizeMode::Squash,
                ..ImagePreprocess::siglip()
            });
            spec.caption = Some(CaptionConfig {
                decoder_start_token_id: 50_256,
                eos_token_id: 50_256,
                encoder_output: Some("last_hidden_state".into()),
                decoder_output: Some("logits".into()),
            });
        }
        ModelKind::ImageGen => {
            spec.max_length = 77;
            spec.generation = Some(GenerationConfig {
                pad_token_id: 0,
                ..GenerationConfig::default()
            });
        }
    }
    spec
}

pub fn recommended(kind: ModelKind) -> Vec<RecommendedModel> {
    ENTRIES
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| RecommendedModel {
            id: entry.id.to_string(),
            name: entry.title.to_string(),
            size_hint: size_hint(bytes(entry)),
            kind: kind.slug().to_string(),
            size_bytes: bytes(entry),
            license: entry.license.to_string(),
        })
        .collect()
}

pub fn recommended_spec(id: &str) -> Option<ModelSpec> {
    ENTRIES.iter().find(|entry| entry.id == id.trim()).map(spec)
}

pub fn all_recommended() -> Vec<RecommendedModel> {
    ModelKind::ALL.into_iter().flat_map(recommended).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onnx::setup::validate_spec;

    #[test]
    fn every_kind_has_a_pinned_valid_recommendation() {
        for kind in ModelKind::ALL {
            let models = recommended(kind);
            assert_eq!(models.len(), 1, "{kind:?}");
            let model = &models[0];
            assert_eq!(model.kind, kind.slug());
            assert!(model.size_bytes > 0);
            let spec = recommended_spec(&model.id).expect("spec");
            validate_spec(&spec).expect("valid spec");
            assert_eq!(spec.declared_bytes(), model.size_bytes);
            for file in &spec.files {
                assert!(file.url.starts_with("https://huggingface.co/"));
                assert!(!file.url.contains("/resolve/main/"), "{}", file.url);
            }
        }
        assert_eq!(all_recommended().len(), ModelKind::ALL.len());
        assert!(recommended_spec("nope").is_none());
    }

    #[test]
    fn size_hints_are_human_readable() {
        assert_eq!(size_hint(5_000), "1 MB");
        assert_eq!(size_hint(250 * 1024 * 1024), "250 MB");
        assert_eq!(size_hint(5 * 1024 * 1024 * 1024), "5.0 GB");
    }
}
