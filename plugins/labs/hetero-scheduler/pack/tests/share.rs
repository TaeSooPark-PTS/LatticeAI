//! The same answers on every processor and for every way to share the layers.

use hetero_scheduler_pack::card::{cards, Card, Desk, PIECE};
use hetero_scheduler_pack::work::Crew;
use hetero_scheduler_pack::HeteroScheduler;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::json;
use small_model::math::Dice;
use small_model::model::line;
use small_model::{Cache, Config, Model};

const CONFIG: &[u8] = include_bytes!("../../../small-model/tests/toy/config.json");
const WEIGHTS: &[u8] = include_bytes!("../../../small-model/tests/toy/model.safetensors");

/// A real processor where there is one, and otherwise one that is played. Nothing where the
/// computer has neither.
fn any_cards() -> PackResult<Vec<Card>> {
    let real = cards(false)?;
    if real.is_empty() {
        cards(true)
    } else {
        Ok(real)
    }
}

fn model(layers: usize, bias: bool) -> Model {
    let config = Config {
        vocab: 100,
        width: 48,
        inner: 128,
        layers,
        heads: 6,
        groups: 2,
        head: 8,
        eps: 1e-5,
        theta: 10_000.0,
        bias,
        tied: true,
    };
    let mut model = Model::blank(config, &mut Dice(5));
    let mut dice = Dice(6);
    for part in model.layers.iter_mut().flat_map(|layer| &mut layer.parts) {
        for one in part.bias.iter_mut().flatten() {
            *one = dice.normal() * 0.1;
        }
    }
    for one in &mut model.words {
        *one *= 40.0;
    }
    model
}

fn farthest(one: &[f32], other: &[f32]) -> f32 {
    let pairs = one.iter().zip(other);
    pairs
        .map(|(one, other)| (one - other).abs())
        .fold(0.0, f32::max)
}

#[test]
fn a_graphics_processor_gives_the_same_numbers() -> PackResult<()> {
    for card in any_cards()? {
        for bias in [false, true] {
            let model = model(2, bias);
            let config = &model.config;
            assert!(card.takes(config));
            let mut desk = Desk::new(&card, config, 100);
            for (at, layer) in model.layers.iter().enumerate() {
                desk.take(at, layer)?;
            }
            let mut cache = Cache::default();
            let words: Vec<u32> = (0..70).map(|at| at * 37 % 100).collect();
            for (start, count) in [(0, PIECE), (PIECE, 1), (PIECE + 1, 5)] {
                let x = model.enter(&words[start..start + count]);
                let steps = line(start, count);
                let main = model.run(0..2, x.clone(), &steps, &mut cache);
                let all: Vec<usize> = (0..count).collect();
                cache.keep(&all, config.head);
                let far = farthest(&main, &desk.run(&[0, 1], &x, start)?);
                assert!(far < 2e-3, "{far} at {start}, bias {bias}");
            }
            let (own, others) = (cache.rows(1, config.head), desk.rows(1, 70)?);
            assert!(farthest(&own[0], &others[0]) < 2e-3);
            assert!(farthest(&own[1], &others[1]) < 2e-3);
        }
    }
    Ok(())
}

#[test]
fn every_way_to_share_gives_the_same_answer() -> PackResult<()> {
    let model = model(3, false);
    let asked: Vec<u32> = (0..150).map(|at| at * 31 % 100).collect();
    let cards = any_cards()?;
    let cards = &cards[..cards.len().min(1)];
    let whole = Crew::new(&model, &[], (&vec![3], &vec![3]), 170)?;
    let whole = whole.answer(&asked, 12, &|| false, |_| true)?;
    if cards.is_empty() {
        return Ok(());
    }
    for question in 0..=3 {
        for answer in 0..=3 {
            let shares = (&vec![question, 3 - question], &vec![answer, 3 - answer]);
            let crew = Crew::new(&model, cards, shares, 170)?;
            let told = crew.answer(&asked, 12, &|| false, |_| true)?;
            assert_eq!(told.words, whole.words, "{question} {answer}");
        }
    }
    Ok(())
}

fn host() -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<HeteroScheduler>()?
        .file("model", "config.json", "application/json", CONFIG)
        .file(
            "model",
            "model.safetensors",
            "application/octet-stream",
            WEIGHTS,
        ))
}

#[test]
fn the_pack_answers_and_compares() -> PackResult<()> {
    let input = json!({"prompt": "copy bako>", "most": 8, "compare": true, "played": true});
    let told = host()?.run::<HeteroScheduler>("ask", input)?.output;
    assert_eq!(told["same"], json!(true), "{told}");
    assert!(told["speed_gain"].as_f64().is_some_and(|gain| gain > 0.0));
    let layers = |name: &str| -> u64 {
        let all = told["processors"].as_array().into_iter().flatten();
        all.filter_map(|one| one[name].as_u64()).sum()
    };
    assert_eq!((layers("question_layers"), layers("answer_layers")), (2, 2));
    let look = host()?.run::<HeteroScheduler>("look", json!({}))?.output;
    assert!(look["expected_speed_gain"]
        .as_f64()
        .is_some_and(|gain| gain >= 1.0));
    Ok(())
}

#[test]
fn saving_needs_to_know_the_watts() -> PackResult<()> {
    let input = json!({"prompt": "copy bako>", "aim": "saving"});
    let refused = host()?.run::<HeteroScheduler>("ask", input);
    let code = refused.err().map(|error| (error.code, error.field));
    let place = Some("/watts".to_string());
    assert_eq!(code, Some((ErrorCode::InvalidInput, place)));
    let input = json!({"prompt": "copy bako>", "aim": "saving", "most": 2,
        "watts": {"idle": 5.0, "main": 30.0, "graphics": 60.0}});
    host()?.run::<HeteroScheduler>("ask", input)?;
    Ok(())
}
