//! Guesses never change an answer, good or bad, and the pack uses the way that it measured.

use std::error::Error;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};
use small_model::files::{write, Exact, Tensors};
use small_model::math::Dice;
use small_model::{Config, Model};
use speculative_next_pack::draft::{answer, Draft, Shape};
use speculative_next_pack::trial::{Kind, Trial};
use speculative_next_pack::SpeculativeNext;

type Checked<T = ()> = Result<T, Box<dyn Error>>;

const CONFIG: &[u8] = include_bytes!("../../../small-model/tests/toy/config.json");
const WEIGHTS: &[u8] = include_bytes!("../../../small-model/tests/toy/model.safetensors");
const BYTES: &str = "application/octet-stream";

fn toy() -> PackResult<Model> {
    Model::read(Config::read(CONFIG)?, &Tensors::read(&[WEIGHTS])?)
}

/// The same model with some noise, so that it is right only sometimes.
fn worse(noise: f32) -> PackResult<Model> {
    let mut model = toy()?;
    let mut dice = Dice(4);
    for word in &mut model.words {
        *word += noise * dice.normal();
    }
    Ok(model)
}

fn asked(text: &str) -> Vec<u32> {
    text.bytes().map(u32::from).collect()
}

const ASKED: [&str; 4] = ["copy bako>", "first dibo kaki>", "copy x", "no such task"];
const TREE: Shape = Shape {
    branches: 3,
    depth: 6,
    nodes: 14,
    floor: 0.02,
    level: 0.0,
};

#[test]
fn an_answer_is_the_same_with_any_guesses() -> Checked {
    let large = toy()?;
    let blank = Model::blank(large.config.clone(), &mut Dice(9));
    let some = Draft::among(worse(0.0)?, (0..123).rev().collect())?;
    assert!(Draft::among(worse(0.0)?, vec![70_000]).is_err());
    for (small, good) in [
        (worse(0.0)?.into(), true),
        (some, true),
        (worse(0.02)?.into(), false),
        (blank.into(), false),
    ] {
        for question in ASKED {
            let question = asked(question);
            let ask = |shape: &Shape, most: usize| {
                answer(&large, &small, &question, most, shape, |_| false)
            };
            let plain = ask(&Kind::Plain.shape(&TREE, TREE.floor), 40);
            assert_eq!((plain.words.len(), plain.calls, plain.guessed), (40, 39, 0));
            for most in [1, 2, 7, 40] {
                for kind in [Kind::Line, Kind::Tree] {
                    let told = ask(&kind.shape(&TREE, TREE.floor), most);
                    assert_eq!(told.words, plain.words[..most]);
                    assert_eq!(told.words.len(), 1 + told.calls + told.right);
                }
            }
            if good {
                assert!(ask(&TREE, 40).calls < 20);
            }
        }
    }
    Ok(())
}

#[test]
fn a_tree_needs_fewer_calls_than_a_line_when_the_small_model_is_unsure() -> Checked {
    let (large, small) = (toy()?, Draft::from(worse(0.05)?));
    let calls = |kind: Kind| -> usize {
        let shape = kind.shape(&TREE, TREE.floor);
        let count = |text: &str| answer(&large, &small, &asked(text), 40, &shape, |_| false).calls;
        ASKED.iter().map(|text| count(text)).sum()
    };
    let (plain, line, tree) = (calls(Kind::Plain), calls(Kind::Line), calls(Kind::Tree));
    assert!(tree < line && line < plain, "{plain} {line} {tree}");
    Ok(())
}

fn host() -> PackResult<MemoryHost> {
    let small = write(&worse(0.02)?.named(), &json!({}), Exact::Full);
    Ok(MemoryHost::for_pack::<SpeculativeNext>()?
        .file("model", "config.json", "application/json", CONFIG)
        .file("model", "model.safetensors", BYTES, WEIGHTS)
        .file("draft", "config.json", "application/json", CONFIG)
        .file("draft", "model.safetensors", BYTES, &small))
}

#[test]
fn the_pack_measures_and_never_guesses_on_the_battery_without_a_saving() -> Checked {
    let ask = |host: &MemoryHost| -> PackResult<Value> {
        let input = json!({"prompt": "copy bako>", "most": 5});
        Ok(host.run::<SpeculativeNext>("ask", input)?.output)
    };
    let fresh = host()?;
    assert_eq!(ask(&fresh)?["way"], "tree");
    let away = fresh.power(false, false);
    let output = ask(&away)?;
    assert_eq!(
        (&output["way"], &output["answer"]),
        (&json!("plain"), &json!("bako\n"))
    );

    let lines: Vec<String> = ASKED
        .iter()
        .map(|text| json!({"prompt": text}).to_string())
        .collect();
    let host = host()?.file(
        "questions",
        "q.jsonl",
        "application/jsonl",
        lines.join("\n").as_bytes(),
    );
    let output = host
        .run::<SpeculativeNext>("try", json!({"most": 24}))?
        .output;
    assert_eq!(output["same"], true);
    assert_eq!(output["plain"]["words"], 96);
    let trial: Trial = serde_json::from_value(output)?;
    assert_eq!(trial.reached, trial.tree_over_line >= 1.2);
    Ok(())
}

#[test]
fn the_way_follows_the_measurement() -> Checked {
    let way = |speed: f64| {
        json!({
            "words": 9, "seconds": 1.0, "words_per_second": speed, "joules_per_word": null,
            "words_per_call": 1.0, "right": 0.5
        })
    };
    let trial = |plain: f64, line: f64, tree: f64, gain: Option<f64>| -> Checked<Trial> {
        Ok(serde_json::from_value(json!({
            "plain": way(plain), "line": way(line), "tree": way(tree), "floor": 0.1, "same": true,
            "tree_over_line": tree / line, "tree_over_plain": tree / plain,
            "energy_gain": gain, "reached": false
        }))?)
    };
    let best = |trial: &Trial, mains| Trial::best(Some(trial), mains);
    assert_eq!(best(&trial(3.0, 2.0, 1.0, None)?, true), Kind::Plain);
    assert_eq!(best(&trial(1.0, 3.0, 2.0, None)?, true), Kind::Line);
    assert_eq!(best(&trial(1.0, 2.0, 3.0, None)?, true), Kind::Tree);
    assert_eq!(best(&trial(1.0, 2.0, 3.0, None)?, false), Kind::Plain);
    assert_eq!(best(&trial(1.0, 2.0, 3.0, Some(1.09))?, false), Kind::Plain);
    assert_eq!(best(&trial(1.0, 2.0, 3.0, Some(1.10))?, false), Kind::Tree);
    Ok(())
}
