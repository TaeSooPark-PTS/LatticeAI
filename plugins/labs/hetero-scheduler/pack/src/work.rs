//! Runs a model by a plan, on the main processor and on graphics processors.

use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use small_model::model::line;
use small_model::talk::Pick;
use small_model::{Cache, Config, Model};

use crate::card::{Card, Desk, PIECE};
use crate::plan::{owners, Costs, Share};

/// Rounds of a measurement. The fastest one counts, and the first ones warm the processor up.
const ROUNDS: usize = 5;

/// A processor with the layers that it holds. The first one is always the main processor.
enum Place<'a> {
    /// What each layer remembers. Every layer runs by itself, so each has its own.
    Main(&'a Model, Vec<Cache>),
    Card(Box<Desk<'a>>),
}

fn main_place(model: &Model) -> Place<'_> {
    Place::Main(model, vec![Cache::default(); model.layers.len()])
}

impl Place<'_> {
    fn run(&mut self, layers: &[usize], x: Vec<f32>, start: usize) -> PackResult<Vec<f32>> {
        match self {
            Self::Card(desk) => desk.run(layers, &x, start),
            Self::Main(model, caches) => {
                let count = x.len() / model.config.width;
                let steps = line(start, count);
                let all: Vec<usize> = (0..count).collect();
                Ok(layers.iter().fold(x, |x, at| {
                    let cache = &mut caches[*at];
                    let x = model.run(*at..at + 1, x, &steps, cache);
                    cache.keep(&all, model.config.head);
                    x
                }))
            }
        }
    }

    fn rows(&self, at: usize, count: usize) -> PackResult<[Vec<f32>; 2]> {
        match self {
            Self::Main(model, caches) => Ok(caches[at].rows(at, model.config.head)),
            Self::Card(desk) => desk.rows(at, count),
        }
    }

    fn fill(&mut self, at: usize, rows: &[Vec<f32>; 2]) -> PackResult<()> {
        match self {
            Self::Main(model, caches) => {
                let size = (model.config.groups, model.config.head);
                caches[at].fill(at, rows, size);
                Ok(())
            }
            Self::Card(desk) => desk.fill(at, rows),
        }
    }
}

/// Bytes that a layer takes on a graphics processor.
pub fn layer_bytes(config: &Config, room: usize) -> usize {
    let matrices = 2 * config.heads * config.head + 2 * config.groups * config.head;
    let own = config.width * (matrices + 3 * config.inner);
    (own + 2 * room * config.groups * config.head) * 4
}

/// Measures one processor with the first layer of the model, in the middle of a text of this many
/// words. `card` is nothing for the main one, and `most` is how many layers it has room for.
pub fn measure(model: &Model, card: Option<&Card>, text: usize, most: usize) -> PackResult<Costs> {
    let config = &model.config;
    let seen = text / 2;
    let before = vec![0.01; seen * config.groups * config.head];
    let before = [before.clone(), before];
    let mut place = match card {
        None => main_place(model),
        Some(card) => {
            let mut desk = Desk::new(card, config, seen + PIECE);
            desk.take(0, &model.layers[0])?;
            Place::Card(Box::new(desk))
        }
    };
    if seen > 0 {
        place.fill(0, &before)?;
    }
    let mut time = |deep: &[usize], count: usize| -> PackResult<f64> {
        let x = vec![0.1; count * config.width];
        let mut best = f64::MAX;
        for _ in 0..ROUNDS {
            if let Place::Main(model, caches) = &mut place {
                caches[0].shorten(seen, model.config.head);
            }
            let x = x.clone();
            let start = Instant::now();
            place.run(deep, x, seen)?;
            best = best.min(start.elapsed().as_secs_f64());
        }
        Ok(best)
    };
    let mut both = |count: usize| -> PackResult<(f64, f64)> {
        let trip = time(&[], count)?;
        Ok(((time(&[0], count)? - trip).max(0.0), trip))
    };
    let (piece, piece_trip) = both(PIECE)?;
    let (word, word_trip) = both(1)?;
    Ok(Costs {
        piece,
        piece_trip,
        word,
        word_trip,
        most: most.min(model.layers.len()),
        watts: None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub words: Vec<u32>,
    pub question_seconds: f64,
    pub answer_seconds: f64,
}

fn layers_of(share: &[usize], place: usize) -> Vec<usize> {
    let owners = owners(share).into_iter().enumerate();
    owners
        .filter(|(_, owner)| *owner == place)
        .map(|(at, _)| at)
        .collect()
}

/// Everything ready to answer by one plan.
pub struct Crew<'a> {
    model: &'a Model,
    places: Vec<Place<'a>>,
    question: Share,
    answer: Share,
}

impl<'a> Crew<'a> {
    pub fn new(
        model: &'a Model,
        cards: &'a [Card],
        (question, answer): (&Share, &Share),
        room: usize,
    ) -> PackResult<Self> {
        let mut places = vec![main_place(model)];
        for (at, card) in cards.iter().enumerate() {
            let mut desk = Desk::new(card, &model.config, room);
            for share in [question, answer] {
                for layer in layers_of(share, at + 1) {
                    if !desk.has(layer) {
                        desk.take(layer, &model.layers[layer])?;
                    }
                }
            }
            places.push(Place::Card(Box::new(desk)));
        }
        Ok(Self {
            model,
            places,
            question: question.clone(),
            answer: answer.clone(),
        })
    }

    /// Reads all of the question but its last word, every processor at another piece of it.
    fn read(&mut self, asked: &[u32], stop: &dyn Fn() -> bool) -> PackResult<()> {
        let question = &self.question;
        std::thread::scope(|scope| {
            let (enter, first) = channel();
            let mut from: Receiver<(usize, Vec<f32>)> = first;
            let mut running = Vec::new();
            for (at, place) in self.places.iter_mut().enumerate() {
                let layers = layers_of(question, at);
                if layers.is_empty() {
                    continue;
                }
                let (to, next) = channel();
                let work = std::mem::replace(&mut from, next);
                running.push(scope.spawn(move || -> PackResult<()> {
                    for (start, x) in work {
                        if to.send((start, place.run(&layers, x, start)?)).is_err() {
                            break;
                        }
                    }
                    Ok(())
                }));
            }
            for (at, piece) in asked.chunks(PIECE).enumerate() {
                if stop() || enter.send((at * PIECE, self.model.enter(piece))).is_err() {
                    break;
                }
            }
            drop(enter);
            for _ in from {}
            for thread in running {
                let ended = thread.join();
                ended.map_err(|_| PackError::internal("a processor stopped"))??;
            }
            Ok(())
        })
    }

    /// Hands over what layers remember that change their processor for the answer.
    fn hand_over(&mut self, count: usize) -> PackResult<()> {
        if count == 0 {
            return Ok(());
        }
        let moves = owners(&self.question).into_iter().zip(owners(&self.answer));
        for (at, (from, to)) in moves.enumerate() {
            if from != to {
                let rows = self.places[from].rows(at, count)?;
                self.places[to].fill(at, &rows)?;
            }
        }
        Ok(())
    }

    /// Answers with the likeliest words. `more` sees the answer so far and may end it.
    pub fn answer(
        mut self,
        asked: &[u32],
        most: usize,
        stop: &dyn Fn() -> bool,
        mut more: impl FnMut(&[u32]) -> bool,
    ) -> PackResult<Told> {
        let start = Instant::now();
        let Some((last, before)) = asked.split_last() else {
            return Err(PackError::invalid("the question is empty").at("/prompt"));
        };
        self.read(before, stop)?;
        self.hand_over(before.len())?;
        let question_seconds = start.elapsed().as_secs_f64();
        let start = Instant::now();
        let shares: Vec<Vec<usize>> = (0..self.places.len())
            .map(|at| layers_of(&self.answer, at))
            .collect();
        let (mut words, mut now) = (Vec::new(), *last);
        while words.len() < most {
            if stop() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            let mut x = self.model.enter(&[now]);
            let places = self.places.iter_mut().zip(&shares);
            for (place, layers) in places.filter(|(_, layers)| !layers.is_empty()) {
                x = place.run(layers, x, before.len() + words.len())?;
            }
            now = Pick::Best.choose(&self.model.leave(&x));
            words.push(now);
            if !more(&words) {
                break;
            }
        }
        Ok(Told {
            words,
            question_seconds,
            answer_seconds: start.elapsed().as_secs_f64(),
        })
    }
}
