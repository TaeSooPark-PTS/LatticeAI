//! The same numbers as the models that others publish: tiny random ones, answered by `transformers`.

use std::error::Error;
use std::fs;
use std::path::Path;

use serde::Deserialize;
use serde_json::json;
use small_model::files::{write, Exact, Tensors};
use small_model::model::line;
use small_model::train::Learn;
use small_model::wear::Worn;
use small_model::{Cache, Config, Model, Words};

type Checked<T = ()> = Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
struct Expected {
    tokens: Vec<u32>,
    loss: f32,
    logits: Vec<Vec<f32>>,
}

fn file(name: &str) -> std::io::Result<Vec<u8>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read(folder.join("tests/reference").join(name))
}

fn published(name: &str) -> Checked<Model> {
    let config = Config::read(&file(&format!("{name}/config.json"))?)?;
    let weights = file(&format!("{name}/model.safetensors"))?;
    Ok(Model::read(config, &Tensors::read(&[&weights])?)?)
}

fn answers(model: &Model, name: &str) -> Checked<Expected> {
    let expected: Expected = serde_json::from_slice(&file(&format!("{name}/expected.json"))?)?;
    let steps = line(0, expected.tokens.len());
    let found = model.step(&expected.tokens, &steps, &mut Cache::default());
    let wanted = expected.logits.concat();
    assert_eq!(found.len(), wanted.len());
    for (one, other) in found.iter().zip(&wanted) {
        assert!((one - other).abs() < 2e-5, "{name}: {one} is not {other}");
    }
    Ok(expected)
}

fn same(name: &str) -> Checked {
    let model = published(name)?;
    let expected = answers(&model, name)?;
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

#[test]
fn adapters_from_peft_answer_the_same_and_go_back_unchanged() -> Checked {
    for name in ["lora", "dora"] {
        let mut model = published("llama")?;
        let about: Worn = serde_json::from_slice(&file(&format!("{name}/adapter_config.json"))?)?;
        let weights = file(&format!("{name}/adapter_model.safetensors"))?;
        model.wear(&about, &Tensors::read(&[&weights])?)?;
        answers(&model, name)?;
        let (tensors, again) = model.worn().ok_or("no adapter")?;
        let written = write(&tensors, &json!({"format": "pt"}), Exact::Full);
        assert_eq!(again, about);
        let mut other = published("llama")?;
        other.wear(&again, &Tensors::read(&[&written])?)?;
        assert_eq!(other, model);
        other.fold();
        answers(&other, name)?;
    }
    Ok(())
}

#[test]
fn an_adapter_for_another_model_is_refused() -> Checked {
    let mut model = published("llama")?;
    model.layers.pop();
    let about: Worn = serde_json::from_slice(&file("lora/adapter_config.json")?)?;
    let weights = file("lora/adapter_model.safetensors")?;
    assert!(model.wear(&about, &Tensors::read(&[&weights])?).is_err());
    Ok(())
}

#[test]
fn a_text_becomes_the_same_numbers() -> Checked {
    #[derive(Deserialize)]
    struct Line {
        text: String,
        numbers: Vec<u32>,
    }
    let words = Words::read(&file("words/tokenizer.json")?)?;
    let line: Line = serde_json::from_slice(&file("words/expected.json")?)?;
    assert_eq!(words.numbers(&line.text)?, line.numbers);
    assert_eq!(words.text(&line.numbers)?, "Water 나무 on Monday ");
    assert!(words.fits(300) && !words.fits(299));
    Ok(())
}
