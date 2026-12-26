//! Teaches an adapter while the computer is plugged in and has nothing else to do.

use std::thread::{available_parallelism, sleep};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use small_model::math::Dice;
use small_model::talk::Pick;
use small_model::train::{blend, Held, Learn, Learner};
use small_model::{Model, Words};

const LOOK: Duration = Duration::from_secs(1);
/// Texts that the model writes before it learns, and is held to while it learns.
const OWN_TEXTS: usize = 96;
const OWN_LENGTH: usize = 48;
/// Beginnings of all kinds of text, so that what the model writes is not all alike.
const BEGINNINGS: [&str; 12] = [
    "Question:",
    "질문:",
    "The",
    "Why",
    "What is",
    "1.",
    "def ",
    "Once",
    "오늘",
    "사람은",
    "다음 중",
    "Answer:",
];

/// How the lessons go.
#[derive(Debug, Clone, Copy)]
pub struct Lessons {
    /// Steps that the adapter already has.
    pub done: usize,
    pub steps: usize,
    pub rate: f32,
    pub batch: usize,
    /// How much staying as it was counts against learning. Nothing is held at 0.
    pub hold: f32,
    /// Learns while somebody works on the computer, too. It never learns from the battery.
    pub anytime: bool,
    pub until: Instant,
}

/// What came of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Learned {
    pub steps: usize,
    /// Loss of the first and the last steps, for each word.
    pub before: f32,
    pub after: f32,
}

/// Cuts texts into parts that fit.
pub fn parts(texts: &[Vec<u32>], longest: usize) -> Vec<Vec<u32>> {
    texts
        .iter()
        .flat_map(|text| text.chunks(longest))
        .filter(|part| part.len() > 1)
        .map(<[u32]>::to_vec)
        .collect()
}

/// Waits for the computer. False when the time ran out first.
fn rested(host: &dyn Host, lessons: &Lessons, permille: u32) -> PackResult<bool> {
    let mut told = false;
    loop {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        if Instant::now() >= lessons.until {
            return Ok(false);
        }
        let power = host.power()?;
        if power.mains && (power.spare || lessons.anytime) {
            return Ok(true);
        }
        if !told {
            let text = if power.mains {
                "waiting until nobody needs the computer"
            } else {
                "waiting for the power cable"
            };
            host.progress(permille, text);
            told = true;
        }
        sleep(LOOK);
    }
}

/// Lets the model write texts of its own and remembers what it thinks of them. Ask it before it
/// learns: these stand for all it already knows, and no text of anyone else is needed.
pub fn memories(
    host: &dyn Host,
    model: &Model,
    words: &Words,
    lessons: &Lessons,
    dice: &mut Dice,
) -> PackResult<Vec<Held>> {
    let beginnings: Vec<Vec<u32>> = BEGINNINGS
        .iter()
        .filter_map(|text| words.numbers(text).ok())
        .filter(|numbers| !numbers.is_empty())
        .collect();
    let threads = available_parallelism().map_or(1, usize::from);
    let mut held = Vec::new();
    while lessons.hold > 0.0 && held.len() < OWN_TEXTS && !beginnings.is_empty() {
        if !rested(host, lessons, 0)? {
            break;
        }
        let started: Vec<_> = (held.len()..OWN_TEXTS.min(held.len() + threads))
            .map(|at| (&beginnings[at % beginnings.len()], Dice(dice.draw())))
            .collect();
        let made: Vec<Held> = std::thread::scope(|scope| {
            let working: Vec<_> = started
                .into_iter()
                .map(|(beginning, mut dice)| {
                    scope.spawn(move || {
                        let mut pick = Pick::Chance(1.0, &mut dice);
                        let text = model.answer(beginning, OWN_LENGTH, &mut pick, |_| false);
                        model.remember(&[&beginning[..], &text[..]].concat())
                    })
                })
                .collect();
            working
                .into_iter()
                .filter_map(|one| one.join().ok())
                .collect()
        });
        if made.is_empty() {
            return Err(PackError::internal("the model could not write a text"));
        }
        held.extend(made);
        host.progress(0, "remembering what the model knows");
    }
    Ok(held)
}

/// Goes through the texts in a random order, again and again.
pub fn learn(
    host: &dyn Host,
    model: &mut Model,
    texts: &[Vec<u32>],
    held: &[Held],
    lessons: &Lessons,
    dice: &mut Dice,
) -> PackResult<Learned> {
    let threads = available_parallelism().map_or(1, usize::from);
    let mut learner = Learner::new(lessons.rate, 0.0);
    let mut order: Vec<usize> = Vec::new();
    let mut losses = Vec::new();
    let mut steps = lessons.done;
    let warm = (lessons.steps / 20).clamp(1, 50) as f32;
    while steps < lessons.steps {
        let permille = (steps * 950 / lessons.steps) as u32;
        if !rested(host, lessons, permille)? {
            break;
        }
        let mut chosen: Vec<&[u32]> = Vec::with_capacity(lessons.batch);
        while chosen.len() < lessons.batch.min(texts.len()) {
            if order.is_empty() {
                order = (0..texts.len()).collect();
                for at in (1..order.len()).rev() {
                    order.swap(at, dice.below(at + 1));
                }
            }
            chosen.extend(order.pop().map(|at| &texts[at][..]));
        }
        let longest = chosen.iter().map(|text| text.len()).max().unwrap_or(0);
        let counts = vec![true; longest];
        let batch: Vec<_> = chosen
            .iter()
            .map(|text| (*text, &counts[..text.len()]))
            .collect();
        let (loss, counted, mut slopes) = model.learn_all(&batch, Learn::Adapters, threads);
        let loss = loss / counted.max(1) as f32;
        if !loss.is_finite() {
            let text = "the lessons went wrong; a lower rate may help";
            return Err(PackError::invalid(text).at("/rate"));
        }
        losses.push(loss);
        if !held.is_empty() {
            let some: Vec<&Held> = (0..lessons.batch)
                .map(|_| &held[dice.below(held.len())])
                .collect();
            let (_, places, back) = model.hold_all(&some, Learn::Adapters, threads);
            let scale = lessons.hold * counted as f32 / places.max(1) as f32;
            blend(&mut slopes, &back, scale);
        }
        let through = steps as f32 / lessons.steps as f32;
        let up = ((losses.len()) as f32 / warm).min(1.0);
        let part = up * (0.5 + 0.5 * (std::f32::consts::PI * through).cos()).max(0.05);
        learner.step(model, &slopes, counted, part);
        steps += 1;
        host.progress(permille, &format!("step {steps} of {}", lessons.steps));
    }
    let share = (losses.len() / 10).clamp(1, 20).min(losses.len());
    let mean = |part: &[f32]| part.iter().sum::<f32>() / part.len().max(1) as f32;
    Ok(Learned {
        steps,
        before: mean(&losses[..share]),
        after: mean(&losses[losses.len() - share..]),
    })
}
