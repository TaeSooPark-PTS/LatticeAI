//! Measures the plan against each processor alone: `share <model folder> <text> <characters>
//! <words> [played]`.

use std::error::Error;
use std::io::Write;
use std::path::Path;

use hetero_scheduler_pack::HeteroScheduler;
use lattice_pack_sdk::testing::MemoryHost;
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let [model, text, long, words, others @ ..] = &given[..] else {
        return Err("name a model, a text, its length and the number of words".into());
    };
    let mut host = MemoryHost::for_pack::<HeteroScheduler>()?;
    for name in ["config.json", "model.safetensors"] {
        let bytes = std::fs::read(Path::new(model).join(name))?;
        host = host.file("model", name, "application/octet-stream", &bytes);
    }
    let text = std::fs::read_to_string(text)?;
    let prompt: String = text.chars().take(long.parse()?).collect();
    let input = json!({
        "prompt": prompt,
        "most": words.parse::<usize>()?,
        "compare": true,
        "played": !others.is_empty(),
    });
    let output = host.run::<HeteroScheduler>("ask", input)?.output;
    writeln!(std::io::stdout(), "{output:#}")?;
    Ok(())
}
