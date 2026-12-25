//! Measures the three ways on two models: `compare <model folder> <draft folder> <text> <words>`.
//! The questions are parts of the text.

use std::error::Error;
use std::io::Write;
use std::path::Path;

use lattice_pack_sdk::testing::MemoryHost;
use serde_json::json;
use speculative_next_pack::SpeculativeNext;

const QUESTIONS: usize = 16;
const LONG: usize = 200;

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let [large, small, text, words] = &given[..] else {
        return Err("name both models, a text and the number of words".into());
    };
    let mut host = MemoryHost::for_pack::<SpeculativeNext>()?;
    for (slot, folder) in [("model", large), ("draft", small)] {
        for name in ["config.json", "model.safetensors"] {
            let bytes = std::fs::read(Path::new(folder).join(name))?;
            host = host.file(slot, name, "application/octet-stream", &bytes);
        }
    }
    let text: Vec<char> = std::fs::read_to_string(text)?.chars().collect();
    let lines: Vec<String> = (0..QUESTIONS)
        .map(|at| {
            let start = at * text.len().saturating_sub(LONG) / QUESTIONS;
            let part: String = text[start..].iter().take(LONG).collect();
            json!({ "prompt": part }).to_string()
        })
        .collect();
    let host = host.file(
        "questions",
        "questions.jsonl",
        "application/jsonl",
        lines.join("\n").as_bytes(),
    );
    let input = json!({"most": words.parse::<usize>()?});
    let output = host.run::<SpeculativeNext>("try", input)?.output;
    writeln!(std::io::stdout(), "{output:#}")?;
    Ok(())
}
