//! Makes a small model that continues prose, byte by byte:
//! `prose <folder> <width> <layers> <steps> <texts>`.

use std::error::Error;
use std::io::Write;
use std::path::PathBuf;

use serde_json::json;
use small_model::files::{write, Exact};
use small_model::math::Dice;
use small_model::train::{Learn, Learner};
use small_model::{Config, Model};

const HEAD: usize = 32;
const BATCH: usize = 16;
const LONG: usize = 128;

fn main() -> Result<(), Box<dyn Error>> {
    let mut given = std::env::args().skip(1);
    let folder = PathBuf::from(given.next().ok_or("name a folder")?);
    let mut number = || -> Result<usize, Box<dyn Error>> {
        Ok(given
            .next()
            .ok_or("name width, layers and steps")?
            .parse()?)
    };
    let (width, layers, steps) = (number()?, number()?, number()?);
    let mut text: Vec<u32> = Vec::new();
    for file in given {
        text.extend(std::fs::read(file)?.into_iter().map(u32::from));
    }
    if text.len() <= LONG {
        return Err("give it more to read".into());
    }
    let heads = width / HEAD;
    let config = Config {
        vocab: 256,
        width,
        inner: width * 5 / 2,
        layers,
        heads,
        groups: if heads.is_multiple_of(2) {
            heads / 2
        } else {
            heads
        },
        head: HEAD,
        eps: 1e-5,
        theta: 10_000.0,
        tied: true,
        bias: false,
    };
    let about = json!({
        "model_type": "llama", "vocab_size": config.vocab, "hidden_size": width,
        "intermediate_size": config.inner, "num_hidden_layers": layers,
        "num_attention_heads": heads, "num_key_value_heads": config.groups,
        "head_dim": HEAD, "rms_norm_eps": config.eps, "rope_theta": config.theta,
        "tie_word_embeddings": true
    });
    let mut told = std::io::stdout().lock();
    let mut dice = Dice(1);
    let mut model = Model::blank(config, &mut dice);
    let mut learner = Learner::new(2e-3, 0.01);
    for step in 0..steps {
        let batch: Vec<(&[u32], &[bool])> = (0..BATCH)
            .map(|_| {
                let at = dice.below(text.len() - LONG);
                (&text[at..at + LONG], &[true; LONG][..])
            })
            .collect();
        let (loss, counted, slopes) = model.learn_all(&batch, Learn::Everything, 4);
        let left = (1.0 - step as f32 / steps as f32).max(0.02);
        let part = ((step + 1) as f32 / 50.0).min(1.0) * left;
        learner.step(&mut model, &slopes, counted, part);
        if (step + 1) % 50 == 0 {
            writeln!(told, "step {}: {:.4}", step + 1, loss / counted as f32)?;
        }
    }
    let file = write(&model.named(), &json!({"format": "pt"}), Exact::Half);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("config.json"), serde_json::to_vec(&about)?)?;
    std::fs::write(folder.join("model.safetensors"), file)?;
    Ok(())
}
