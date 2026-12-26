//! Measures the three ways on two models: `compare <model folder> <draft folder> <text> <words>`.
//! The questions are parts of the text, or the lines of the text if it is a `.jsonl` file.
//! Everything after the words is passed on as settings, for example `'{"nodes": 24}'`.

use std::error::Error;
use std::io::Write;
use std::path::Path;

use lattice_pack_sdk::testing::MemoryHost;
use serde_json::{json, Value};
use speculative_next_pack::SpeculativeNext;

const QUESTIONS: usize = 16;
const LONG: usize = 200;

fn parts(text: &str) -> String {
    let text: Vec<char> = text.chars().collect();
    let each = (0..QUESTIONS).map(|at| {
        let start = at * text.len().saturating_sub(LONG) / QUESTIONS;
        let part: String = text[start..].iter().take(LONG).collect();
        json!({ "prompt": part }).to_string()
    });
    each.collect::<Vec<_>>().join("\n")
}

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let [large, small, text, words, settings @ ..] = &given[..] else {
        return Err("name both models, a text and the number of words".into());
    };
    let mut host = MemoryHost::for_pack::<SpeculativeNext>()?;
    for (slot, folder) in [("model", large), ("draft", small)] {
        for name in ["config.json", "model.safetensors", "tokenizer.json"] {
            if !Path::new(folder).join(name).exists() {
                continue;
            }
            let bytes = std::fs::read(Path::new(folder).join(name))?;
            host = host.file(slot, name, "application/octet-stream", &bytes);
        }
    }
    let ready = Path::new(text)
        .extension()
        .is_some_and(|end| end == "jsonl");
    let text = std::fs::read_to_string(text)?;
    let lines = if ready { text } else { parts(&text) };
    let host = host.file(
        "questions",
        "questions.jsonl",
        "application/jsonl",
        lines.as_bytes(),
    );
    let mut input: Value = settings.first().map_or(Ok(json!({})), |all| all.parse())?;
    input["most"] = json!(words.parse::<usize>()?);
    let output = host.run::<SpeculativeNext>("try", input)?.output;
    writeln!(std::io::stdout(), "{output:#}")?;
    Ok(())
}
