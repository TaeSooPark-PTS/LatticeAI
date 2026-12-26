//! Slopes against small changes, and learning in all its ways.

use std::error::Error;

use small_model::adapter::{Adapter, Method};
use small_model::math::{largest, Dice};
use small_model::model::line;
use small_model::train::{Learn, Learner, Slopes};
use small_model::{Cache, Config, Model, Step};

type Checked<T = ()> = Result<T, Box<dyn Error>>;

fn config() -> Config {
    Config {
        vocab: 24,
        width: 16,
        inner: 24,
        layers: 2,
        heads: 4,
        groups: 2,
        head: 4,
        eps: 1e-5,
        theta: 10_000.0,
        tied: false,
        bias: true,
    }
}

fn model(seed: u64) -> Model {
    Model::blank(config(), &mut Dice(seed))
}

fn with(mut model: Model, method: Method, small: bool) -> Model {
    let mut dice = Dice(5);
    if small {
        model.shrink();
    }
    for part in model.layers.iter_mut().flat_map(|layer| &mut layer.parts) {
        let mut adapter = Adapter::new(part, method, 3, 6.0, &mut dice);
        for value in &mut adapter.up {
            *value = dice.normal() * 0.05;
        }
        part.adapter = Some(adapter);
    }
    model
}

const TEXT: [u32; 9] = [3, 7, 1, 7, 20, 3, 9, 1, 2];

fn loss(model: &Model) -> f64 {
    let counts = [true; TEXT.len()];
    f64::from(model.learn(&TEXT, &counts, Learn::Adapters).0)
}

/// Each slope is what the loss does when a learner moves one number a little.
fn check(model: &Model, learn: Learn) -> Checked {
    let (_, counted, slopes) = model.learn(&TEXT, &[true; TEXT.len()], learn);
    assert_eq!(counted, TEXT.len() - 1);
    assert!(!slopes.is_empty());
    for (name, slope) in &slopes {
        let at = (0..slope.len()).max_by(|a, b| slope[*a].abs().total_cmp(&slope[*b].abs()));
        let at = at.ok_or("empty")?;
        let mut one = vec![0.0; slope.len()];
        let moved = |step: f32, one: &mut Vec<f32>| {
            let mut other = model.clone();
            one[at] = step.signum();
            let only = Slopes::from([(name.clone(), one.clone())]);
            Learner::new(step.abs(), 0.0).step(&mut other, &only, 1, 1.0);
            loss(&other)
        };
        let step = 0.004_f32;
        let measured = (moved(-step, &mut one) - moved(step, &mut one)) / f64::from(2.0 * step);
        let wanted = f64::from(slope[at]);
        let far = (measured - wanted).abs() / wanted.abs().max(0.05);
        assert!(
            far < 0.03,
            "{name}[{at}]: {wanted} is measured as {measured}"
        );
    }
    Ok(())
}

#[test]
fn every_slope_is_what_a_small_change_does() -> Checked {
    let mut warm = model(1);
    let mut learner = Learner::new(0.01, 0.0);
    for _ in 0..5 {
        let (_, counted, slopes) = warm.learn(&TEXT, &[true; TEXT.len()], Learn::Everything);
        learner.step(&mut warm, &slopes, counted, 1.0);
    }
    check(&warm, Learn::Everything)?;
    check(&with(warm.clone(), Method::Lora, false), Learn::Adapters)?;
    check(&with(warm, Method::Lora, true), Learn::Adapters)
}

/// A model that knows another text.
fn taught() -> Model {
    let mut model = model(2);
    let mut learner = Learner::new(0.01, 0.0);
    let text: Vec<u32> = (0..24).collect();
    for _ in 0..80 {
        let (_, counted, slopes) = model.learn(&text, &[true; 24], Learn::Everything);
        learner.step(&mut model, &slopes, counted, 1.0);
    }
    model
}

#[test]
fn an_adapter_learns_and_the_model_under_it_stays() {
    for (method, small) in [
        (Method::Lora, false),
        (Method::Dora, false),
        (Method::Lora, true),
    ] {
        let mut model = with(taught(), method, small);
        let before = model.layers[0].parts[0].weight.clone();
        let (first, mut last) = (loss(&model), 0.0);
        let mut learner = Learner::new(0.02, 0.0);
        for _ in 0..150 {
            let (now, counted, slopes) = model.learn(&TEXT, &[true; TEXT.len()], Learn::Adapters);
            assert!(slopes.keys().all(|name| name.contains("lora_")));
            learner.step(&mut model, &slopes, counted, 1.0);
            last = now;
        }
        assert!(
            f64::from(last) < first * 0.6,
            "{method:?}: {first} -> {last}"
        );
        assert_eq!(model.layers[0].parts[0].weight, before);
    }
}

#[test]
fn four_bits_take_an_eighth_and_stay_close() {
    let full = model(3);
    let mut small = full.clone();
    small.shrink();
    let [one, other] = [&full, &small].map(|model| model.layers[0].parts[4].weight.clone());
    assert!(other.bytes() * 7 < one.bytes());
    let (one, other) = (one.full(), other.full());
    let error: f32 = one.iter().zip(&*other).map(|(a, b)| (a - b).powi(2)).sum();
    let whole: f32 = one.iter().map(|value| value * value).sum();
    assert!(error / whole < 0.01, "{}", error / whole);
}

#[test]
fn a_tree_of_drafts_answers_like_each_branch_alone() {
    let model = model(4);
    let vocab = model.config.vocab;
    let row = |all: &[f32], at: usize| all[at * vocab..(at + 1) * vocab].to_vec();
    let mut cache = Cache::default();
    model.step(&TEXT[..5], &line(0, 5), &mut cache);
    cache.keep(&[0, 1, 2, 3, 4], 4);
    let steps = [(5, None), (6, Some(0)), (6, Some(0)), (7, Some(2))];
    let steps = steps.map(|(position, after)| Step { position, after });
    let mut tree = cache.clone();
    let all = model.step(&[8, 9, 10, 11], &steps, &mut tree);
    let close = |one: Vec<f32>, other: Vec<f32>| {
        assert!(one.iter().zip(&other).all(|(a, b)| (a - b).abs() < 1e-4));
        assert_eq!(largest(&one), largest(&other));
    };
    let mut alone = cache.clone();
    let line_of = model.step(&[8, 10, 11], &line(5, 3), &mut alone);
    close(row(&all, 3), row(&line_of, 2));
    let other = model.step(&[8, 9], &line(5, 2), &mut cache.clone());
    close(row(&all, 1), row(&other, 1));
    tree.keep(&[0, 2, 3], 4);
    alone.keep(&[0, 1, 2], 4);
    let next = model.step(&[12], &line(8, 1), &mut tree);
    close(next, model.step(&[12], &line(8, 1), &mut alone));
    tree.shorten(5, 4);
    close(
        row(&model.step(&[8, 9], &line(5, 2), &mut tree), 1),
        row(&other, 1),
    );
}

#[test]
fn layers_run_in_parts_like_all_at_once() {
    let model = model(6);
    let steps = line(0, TEXT.len());
    let whole = model.step(&TEXT, &steps, &mut Cache::default());
    let x = model.run(0..1, model.enter(&TEXT), &steps, &mut Cache::default());
    let x = model.run(1..2, x, &steps, &mut Cache::default());
    assert_eq!(whole, model.leave(&x));
}

#[test]
fn a_model_is_pulled_back_to_what_it_thought() -> Checked {
    let plain = model(4);
    let held = plain.remember(&TEXT);
    let mut moved = with(plain.clone(), Method::Lora, false);
    let far = |model: &Model| f64::from(model.hold(&held, Learn::Adapters).0);
    assert!(far(&plain).abs() < 1e-4, "{}", far(&plain));
    let start = far(&moved);
    assert!(start > 1e-4, "{start}");

    let (_, places, slopes) = moved.hold(&held, Learn::Adapters);
    assert_eq!(places, TEXT.len());
    for (name, slope) in &slopes {
        let at = (0..slope.len()).max_by(|a, b| slope[*a].abs().total_cmp(&slope[*b].abs()));
        let at = at.ok_or("empty")?;
        let there = |step: f32| {
            let mut other = moved.clone();
            let mut one = vec![0.0; slope.len()];
            one[at] = step.signum();
            let only = Slopes::from([(name.clone(), one)]);
            Learner::new(step.abs(), 0.0).step(&mut other, &only, 1, 1.0);
            far(&other)
        };
        let measured = (there(-0.004) - there(0.004)) / 0.008;
        let wanted = f64::from(slope[at]);
        let off = (measured - wanted).abs() / wanted.abs().max(0.05);
        assert!(
            off < 0.05,
            "{name}[{at}]: {wanted} is measured as {measured}"
        );
    }

    let mut learner = Learner::new(0.01, 0.0);
    for _ in 0..40 {
        let (_, places, slopes) = moved.hold_all(&[&held, &held], Learn::Adapters, 2);
        learner.step(&mut moved, &slopes, places, 1.0);
    }
    assert!(far(&moved) < start / 4.0, "{start} -> {}", far(&moved));
    Ok(())
}
