//! The same numbers as the models that others publish: tiny random ones, answered by `transformers`.

use std::error::Error;
use std::fs;
use std::path::Path;

use serde::Deserialize;
use small_model::files::Tensors;
use small_model::model::line;
use small_model::train::Learn;
use small_model::{Cache, Config, Model};

type Checked = Result<(), Box<dyn Error>>;

#[derive(Deserialize)]
struct Expected {
    tokens: Vec<u32>,
    loss: f32,
    logits: Vec<Vec<f32>>,
}

fn same(name: &str) -> Checked {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/reference")
        .join(name);
    let config = Config::read(&fs::read(folder.join("config.json"))?)?;
    let weights = fs::read(folder.join("model.safetensors"))?;
    let expected: Expected = serde_json::from_slice(&fs::read(folder.join("expected.json"))?)?;
    let model = Model::read(config, &Tensors::read(&[&weights])?)?;
    let steps = line(0, expected.tokens.len());
    let found = model.step(&expected.tokens, &steps, &mut Cache::default());
    let wanted = expected.logits.concat();
    assert_eq!(found.len(), wanted.len());
    for (one, other) in found.iter().zip(&wanted) {
        assert!((one - other).abs() < 2e-5, "{name}: {one} is not {other}");
    }
    let (sum, counted, _) = model.learn(
        &expected.tokens,
        &vec![true; expected.tokens.len()],
        Learn::Everything,
    );
    assert!((sum / counted as f32 - expected.loss).abs() < 1e-4);
    Ok(())
}

#[test]
fn a_llama_answers_the_same() -> Checked {
    same("llama")
}

#[test]
fn a_qwen_answers_the_same() -> Checked {
    same("qwen2")
}
