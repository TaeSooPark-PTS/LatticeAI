//! Makes the tiny model that tests of packs work with: `toy <folder> <steps>`. It reads bytes
//! and knows two tasks, `copy word>word` and `first word other>word`.

use std::error::Error;
use std::io::Write;
use std::path::PathBuf;

use serde_json::json;
use small_model::files::{write, Exact};
use small_model::math::Dice;
use small_model::talk::Pick;
use small_model::train::{Learn, Learner};
use small_model::{Config, Model};

const LETTERS: &[u8; 16] = b"abcdefghijklmnop";
const BATCH: usize = 32;

fn word(dice: &mut Dice) -> String {
    let long = 3 + dice.below(3);
    (0..long)
        .map(|_| char::from(LETTERS[dice.below(16)]))
        .collect()
}

/// A question and its answer.
fn task(dice: &mut Dice) -> (String, String) {
    let one = word(dice);
    if dice.below(2) == 0 {
        (format!("copy {one}>"), one)
    } else {
        (format!("first {one} {}>", word(dice)), one)
    }
}

fn numbers(text: &str) -> Vec<u32> {
    text.bytes().map(u32::from).collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut given = std::env::args().skip(1);
    let folder = PathBuf::from(given.next().ok_or("name a folder")?);
    let steps: usize = given.next().ok_or("name the number of steps")?.parse()?;
    let config = Config {
        vocab: 256,
        width: 64,
        inner: 160,
        layers: 2,
        heads: 4,
        groups: 2,
        head: 16,
        eps: 1e-5,
        theta: 10_000.0,
        tied: true,
        bias: false,
    };
    let about = json!({
        "model_type": "llama", "vocab_size": config.vocab, "hidden_size": config.width,
        "intermediate_size": config.inner, "num_hidden_layers": config.layers,
        "num_attention_heads": config.heads, "num_key_value_heads": config.groups,
        "head_dim": config.head, "rms_norm_eps": config.eps, "rope_theta": config.theta,
        "tie_word_embeddings": config.tied
    });
    let mut told = std::io::stdout().lock();
    let mut dice = Dice(3);
    let mut model = Model::blank(config, &mut dice);
    let mut learner = Learner::new(3e-3, 0.01);
    for step in 0..steps {
        let batch: Vec<(Vec<u32>, Vec<bool>)> = (0..BATCH)
            .map(|_| {
                let (asked, answer) = task(&mut dice);
                let text = numbers(&format!("{asked}{answer}\n"));
                let counts = (0..text.len()).map(|at| at >= asked.len()).collect();
                (text, counts)
            })
            .collect();
        let batch: Vec<_> = batch.iter().map(|(a, b)| (&a[..], &b[..])).collect();
        let (loss, counted, slopes) = model.learn_all(&batch, Learn::Everything, 4);
        let left = (1.0 - step as f32 / steps as f32).max(0.02);
        let part = ((step + 1) as f32 / 30.0).min(1.0) * left;
        learner.step(&mut model, &slopes, counted, part);
        if (step + 1) % 200 == 0 {
            writeln!(told, "step {}: {:.4}", step + 1, loss / counted as f32)?;
        }
    }
    let mut right = 0;
    for _ in 0..200 {
        let (asked, answer) = task(&mut dice);
        let ends = |said: &[u32]| said.last() == Some(&u32::from(b'\n'));
        let said = model.answer(&numbers(&asked), 8, &mut Pick::Best, ends);
        right += usize::from(said == numbers(&format!("{answer}\n")));
    }
    writeln!(told, "{right} of 200 new questions right")?;
    let file = write(&model.named(), &json!({"format": "pt"}), Exact::Half);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("config.json"), serde_json::to_vec(&about)?)?;
    std::fs::write(folder.join("model.safetensors"), file)?;
    Ok(())
}
