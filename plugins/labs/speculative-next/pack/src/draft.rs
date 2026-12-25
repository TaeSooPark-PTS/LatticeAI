//! Answers of a large model with the help of a small one that guesses ahead. The large model
//! checks all guesses in one go, so the answer stays exactly its own.

use small_model::math::{largest, softmax};
use small_model::model::line;
use small_model::{Cache, Model, Step};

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

/// The likeliest words, the best first.
fn likely(mut scores: Vec<f32>, count: usize) -> Vec<(u32, f32)> {
    softmax(&mut scores);
    let mut order: Vec<usize> = (0..scores.len()).collect();
    let count = count.min(order.len());
    if count < order.len() {
        order.select_nth_unstable_by(count, |a, b| scores[*b].total_cmp(&scores[*a]));
        order.truncate(count);
    }
    order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]).then(a.cmp(b)));
    order.iter().map(|at| (*at as u32, scores[*at])).collect()
}

/// Guesses on from a text, level by level, the likeliest ways first. Every guess stands after
/// the one that it follows. The first `kept` of them are in the cache of the small model.
fn guess(small: &mut Reader, next: Vec<f32>, shape: &Shape) -> Vec<Guess> {
    let vocab = small.model.config.vocab;
    let start = small.cache.len();
    let mut all: Vec<Guess> = Vec::new();
    let mut open: Vec<Guess> = likely(next, shape.branches)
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
        let Some(depth) = deep.filter(|depth| *depth < shape.depth && all.len() < shape.nodes)
        else {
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
            open.extend(likely(scores.to_vec(), shape.branches).into_iter().map(
                |(word, chance)| Guess {
                    word,
                    after: Some(first + at),
                    depth,
                    chance: guess.chance * chance,
                },
            ));
        }
    }
}

/// Continues a text by at most `most` words, each the likeliest for the large model. `stop` sees
/// the last words and may end the answer.
pub fn answer(
    large: &Model,
    small: &Model,
    asked: &[u32],
    most: usize,
    shape: &Shape,
    mut stop: impl FnMut(&[u32]) -> bool,
) -> Told {
    let mut told = Told::default();
    if asked.is_empty() || most == 0 {
        return told;
    }
    let (mut large, mut small) = (Reader::new(large), Reader::new(small));
    let mut unread = asked.to_vec();
    told.words.push(largest(&large.read(asked)) as u32);
    let mut seen = 0;
    while told.words.len() < most && !stop(&told.words[seen..]) {
        seen = told.words.len();
        let last = told.words[told.words.len() - 1];
        unread.push(last);
        let next = small.read(&unread);
        let guesses = guess(&mut small, next, shape);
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
