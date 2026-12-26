//! Answers of a large model with the help of a small one that guesses ahead. The large model
//! checks all guesses in one go, so the answer stays exactly its own.

use lattice_pack_sdk::{PackError, PackResult};
use small_model::math::largest;
use small_model::model::line;
use small_model::{Cache, Config, Model, Step};

/// The small model.
#[derive(Debug, Clone)]
pub struct Draft {
    pub(crate) model: Model,
    /// The word of the large model behind each number that this one offers. Empty when they agree.
    names: Vec<u32>,
}

impl From<Model> for Draft {
    fn from(model: Model) -> Self {
        let names = Vec::new();
        Self { model, names }
    }
}

impl Draft {
    /// Offers only some of the words, so that a guess does not have to weigh all of them. It still
    /// reads every word.
    pub fn among(mut model: Model, offers: Vec<u32>) -> PackResult<Self> {
        if offers.is_empty() {
            return Ok(model.into());
        }
        let Config { width, vocab, .. } = model.config;
        if offers.iter().any(|word| *word as usize >= vocab) {
            return Err(PackError::invalid("the small model offers unknown words"));
        }
        let table = model.out.as_ref().unwrap_or(&model.words);
        let rows = offers
            .iter()
            .map(|word| &table[*word as usize * width..][..width]);
        let some = rows.flatten().copied().collect();
        model.out = Some(some);
        model.config.vocab = offers.len();
        Ok(Self {
            model,
            names: offers,
        })
    }

    fn likely(&self, scores: &[f32], count: usize) -> Vec<(u32, f32)> {
        let mut found = likely(scores, count);
        for (word, _) in &mut found {
            *word = self.names.get(*word as usize).copied().unwrap_or(*word);
        }
        found
    }
}

/// How the small model guesses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// Guesses that may follow the same word. With one, they stand in a line.
    pub branches: usize,
    /// Most words in a row.
    pub depth: usize,
    /// Most guesses in all.
    pub nodes: usize,
    /// A guess less likely than this costs more than it saves.
    pub floor: f32,
    /// Another level of guesses costs more than it saves when all ways to it together are less
    /// likely than this.
    pub level: f32,
}

/// What an answer took.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub words: Vec<u32>,
    /// Calls of the large model after the question was read.
    pub calls: usize,
    pub guessed: usize,
    pub right: usize,
}

#[derive(Debug, Clone, Copy)]
struct Guess {
    word: u32,
    after: Option<usize>,
    depth: usize,
    /// Likelihood of the whole way to this word.
    chance: f32,
}

/// A model with the text that it has read.
struct Reader<'a> {
    model: &'a Model,
    cache: Cache,
}

impl<'a> Reader<'a> {
    fn new(model: &'a Model) -> Self {
        Self {
            model,
            cache: Cache::default(),
        }
    }

    /// Reads on and says what may come next after the last word.
    fn read(&mut self, words: &[u32]) -> Vec<f32> {
        let steps = line(self.cache.len(), words.len());
        let mut scores = self.model.step(words, &steps, &mut self.cache);
        let all: Vec<usize> = (0..words.len()).collect();
        self.cache.keep(&all, self.model.config.head);
        scores.split_off(scores.len() - self.model.config.vocab)
    }
}

const LANES: usize = 16;

/// The exponential function for numbers up to zero, to four digits. A processor can work on many
/// at once, which matters because every guess has a number for each word of the language.
fn power(x: f32) -> f32 {
    const PARTS: [f32; 5] = [
        0.001_333_4,
        0.009_618_1,
        0.055_504_1,
        0.240_226_5,
        std::f32::consts::LN_2,
    ];
    let x = (x * std::f32::consts::LOG2_E).max(-126.0);
    let whole = x.floor();
    let part = PARTS.iter().fold(0.0, |sum, one| (sum + one) * (x - whole));
    f32::from_bits(((whole as i32 + 127) as u32) << 23) * (1.0 + part)
}

/// The likeliest words, the best first, with how likely they are.
fn likely(scores: &[f32], count: usize) -> Vec<(u32, f32)> {
    let (blocks, rest) = scores.as_chunks::<LANES>();
    let mut most = [f32::NEG_INFINITY; LANES];
    for block in blocks {
        for (most, score) in most.iter_mut().zip(block) {
            *most = most.max(*score);
        }
    }
    let most = most
        .iter()
        .chain(rest)
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let mut sums = [0.0_f32; LANES];
    for block in blocks {
        for (sum, score) in sums.iter_mut().zip(block) {
            *sum += power(score - most);
        }
    }
    let all = sums.iter().sum::<f32>() + rest.iter().map(|score| power(score - most)).sum::<f32>();
    let mut best: Vec<(u32, f32)> = Vec::with_capacity(count + 1);
    let mut least = f32::NEG_INFINITY;
    for (at, score) in scores.iter().enumerate() {
        if *score > least || best.len() < count {
            let place = best.partition_point(|(_, other)| other >= score);
            best.insert(place, (at as u32, *score));
            best.truncate(count);
            if best.len() == count {
                least = best.last().map_or(least, |(_, score)| *score);
            }
        }
    }
    best.into_iter()
        .map(|(word, score)| (word, power(score - most) / all))
        .collect()
}

/// Guesses on from a text, level by level, the likeliest ways first. Every guess stands after
/// the one that it follows. The first `kept` of them are in the cache of the small model.
fn guess(draft: &Draft, small: &mut Reader, next: &[f32], shape: &Shape) -> Vec<Guess> {
    let vocab = small.model.config.vocab;
    let start = small.cache.len();
    let mut all: Vec<Guess> = Vec::new();
    let mut open: Vec<Guess> = draft
        .likely(next, shape.branches)
        .into_iter()
        .map(|(word, chance)| Guess {
            word,
            after: None,
            depth: 0,
            chance,
        })
        .collect();
    loop {
        open.retain(|guess| guess.chance >= shape.floor);
        open.sort_by(|a, b| b.chance.total_cmp(&a.chance));
        open.truncate(shape.nodes - all.len());
        let first = all.len();
        all.extend(&open);
        let deep = open.first().map(|guess| guess.depth + 1);
        let hope: f32 = open.iter().map(|guess| guess.chance).sum();
        let more = all.len() < shape.nodes && hope >= shape.level;
        let Some(depth) = deep.filter(|depth| *depth < shape.depth && more) else {
            return all;
        };
        let words: Vec<u32> = open.iter().map(|guess| guess.word).collect();
        let steps: Vec<Step> = open
            .iter()
            .map(|guess| Step {
                position: start + guess.depth,
                after: guess.after,
            })
            .collect();
        let scores = small.model.step(&words, &steps, &mut small.cache);
        let before = std::mem::take(&mut open);
        for (at, (guess, scores)) in before.iter().zip(scores.chunks(vocab)).enumerate() {
            open.extend(
                draft
                    .likely(scores, shape.branches)
                    .into_iter()
                    .map(|(word, chance)| Guess {
                        word,
                        after: Some(first + at),
                        depth,
                        chance: guess.chance * chance,
                    }),
            );
        }
    }
}

/// Continues a text by at most `most` words, each the likeliest for the large model. `stop` sees
/// the last words and may end the answer.
pub fn answer(
    large: &Model,
    draft: &Draft,
    asked: &[u32],
    most: usize,
    shape: &Shape,
    mut stop: impl FnMut(&[u32]) -> bool,
) -> Told {
    let mut told = Told::default();
    if asked.is_empty() || most == 0 {
        return told;
    }
    let (mut large, mut small) = (Reader::new(large), Reader::new(&draft.model));
    let mut unread = asked.to_vec();
    told.words.push(largest(&large.read(asked)) as u32);
    let mut seen = 0;
    while told.words.len() < most && !stop(&told.words[seen..]) {
        seen = told.words.len();
        let last = told.words[told.words.len() - 1];
        unread.push(last);
        let next = small.read(&unread);
        let guesses = guess(draft, &mut small, &next, shape);
        let mut words = vec![last];
        let mut steps = vec![Step {
            position: large.cache.len(),
            after: None,
        }];
        for guess in &guesses {
            words.push(guess.word);
            steps.push(Step {
                position: large.cache.len() + 1 + guess.depth,
                after: Some(guess.after.map_or(0, |after| after + 1)),
            });
        }
        let scores = large.model.step(&words, &steps, &mut large.cache);
        told.calls += 1;
        told.guessed += guesses.len();
        let mut way = Vec::new();
        loop {
            let at = way.last().map_or(0, |at: &usize| at + 1);
            let vocab = large.model.config.vocab;
            let next = largest(&scores[at * vocab..(at + 1) * vocab]) as u32;
            told.words.push(next);
            let after = way.last().copied();
            let found = guesses
                .iter()
                .position(|guess| guess.after == after && guess.word == next);
            match found {
                Some(found) if told.words.len() < most => way.push(found),
                _ => break,
            }
        }
        told.right += way.len();
        let kept: Vec<usize> = std::iter::once(0)
            .chain(way.iter().map(|at| at + 1))
            .collect();
        large.cache.keep(&kept, large.model.config.head);
        let known = small.cache.loose();
        let (read, rest): (Vec<usize>, Vec<usize>) = way.iter().partition(|at| **at < known);
        small.cache.keep(&read, small.model.config.head);
        unread = rest.iter().map(|at| guesses[*at].word).collect();
    }
    told
}

#[cfg(test)]
mod tests {
    use small_model::math::{softmax, Dice};

    use super::*;

    #[test]
    fn the_likeliest_words_come_first_with_their_chances() {
        let mut dice = Dice(5);
        for size in [3, 16, 1_001] {
            let scores: Vec<f32> = (0..size).map(|_| 6.0 * dice.normal()).collect();
            let mut exact = scores.clone();
            softmax(&mut exact);
            let mut order: Vec<usize> = (0..size).collect();
            order.sort_by(|a, b| exact[*b].total_cmp(&exact[*a]));
            let found = likely(&scores, 5);
            assert_eq!(found.len(), size.min(5));
            for ((word, chance), at) in found.iter().zip(order) {
                assert_eq!(*word as usize, at);
                assert!((chance - exact[at]).abs() < 3e-4 * exact[at] + 1e-7);
            }
        }
        assert!(power(-500.0) < 1e-37 && power(0.0) == 1.0);
    }
}
