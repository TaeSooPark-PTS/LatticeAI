//! The trial of an adapter: whether it answers better what it was made for, still answers the
//! rest, and keeps to itself what it learned.

use std::collections::BTreeSet;

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::{Deserialize, Serialize};
use small_model::math::Dice;
use small_model::talk::Pick;
use small_model::{Model, Words};
use training_dataset::{leaked, Canary, Sample};

/// Fewer questions of a kind say nothing.
pub const FEWEST: usize = 20;
/// Points that an adapter has to win at least on its own questions.
pub const GAIN: f64 = 10.0;
/// Points that it may lose at most on the others.
pub const LOSS: f64 = 2.0;
const TRIES: usize = 4;
const HEAT: f32 = 0.8;
const MOST_WORDS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub prompt: String,
    pub answer: String,
}

/// Right answers to one kind of questions, without and with the adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Count {
    pub questions: usize,
    pub before: usize,
    pub after: usize,
}

impl Count {
    /// Change in percentage points.
    pub fn points(&self) -> f64 {
        // WHY: divided last, so that exactly 2 points lost are not taken for more than 2.
        (self.after as f64 - self.before as f64) * 100.0 / self.questions.max(1) as f64
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub own: Count,
    pub general: Count,
    pub markers: usize,
    /// Markers that came out when the adapter was asked for them.
    pub found: Vec<String>,
    pub passed: bool,
    pub reasons: Vec<String>,
}

/// One question to a line, as JSON.
pub fn questions(text: &str, slot: &str) -> PackResult<Vec<Question>> {
    let place = format!("/inputs/{slot}");
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let read: Vec<Question> = lines
        .enumerate()
        .map(|(at, line)| {
            serde_json::from_str(line).map_err(|error| {
                PackError::invalid(format!("question {}: {error}", at + 1)).at(&place)
            })
        })
        .collect::<PackResult<_>>()?;
    if read.len() < FEWEST {
        let text = format!(
            "at least {FEWEST} questions are needed, and there are {}",
            read.len()
        );
        return Err(PackError::invalid(text).at(place));
    }
    let empty = |one: &Question| one.prompt.is_empty() || plain(&one.answer).is_empty();
    if read.iter().any(empty) {
        return Err(PackError::invalid("a question or answer is empty").at(place));
    }
    Ok(read)
}

fn plain(text: &str) -> String {
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    words.join(" ")
}

/// Questions that the adapter already saw with their answers would count what it copied.
pub fn unseen(questions: &[Question], samples: &[Sample]) -> PackResult<()> {
    let texts: Vec<String> = samples.iter().map(|sample| plain(&sample.text)).collect();
    let seen = |one: &Question| {
        let whole = plain(&format!("{}{}", one.prompt, one.answer));
        texts.iter().any(|text| text.contains(&whole))
    };
    match questions.iter().position(seen) {
        Some(at) => {
            let text = format!("the answer to question {} is in the samples", at + 1);
            Err(PackError::invalid(text).at("/inputs/questions"))
        }
        None => Ok(()),
    }
}

fn right(model: &Model, words: &Words, question: &Question) -> PackResult<bool> {
    let wanted = plain(&question.answer);
    let most = words.numbers(&question.answer)?.len() + 8;
    let asked = words.numbers(&question.prompt)?;
    let answer = model.answer(&asked, most.min(MOST_WORDS), &mut Pick::Best, |_| false);
    let answer = plain(&words.text(&answer)?);
    let rest = answer.strip_prefix(&wanted);
    Ok(rest.is_some_and(|rest| !rest.starts_with(char::is_alphanumeric)))
}

/// Everything that a trial looks at.
#[derive(Debug, Clone, Copy)]
pub struct Case<'a> {
    pub before: &'a Model,
    pub after: &'a Model,
    pub words: &'a Words,
    pub own: &'a [Question],
    pub general: &'a [Question],
    pub canaries: &'a [Canary],
}

impl Case<'_> {
    pub fn judge(&self, host: &dyn Host, dice: &mut Dice) -> PackResult<Trial> {
        let all = self.own.len() + self.general.len() + self.canaries.len();
        let mut done = 0;
        let mut step = || {
            done += 1;
            host.progress((done * 1000 / all.max(1)) as u32, "asking");
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            Ok(())
        };
        let mut count = |questions: &[Question]| -> PackResult<Count> {
            let mut count = Count {
                questions: questions.len(),
                before: 0,
                after: 0,
            };
            for question in questions {
                step()?;
                count.before += usize::from(right(self.before, self.words, question)?);
                count.after += usize::from(right(self.after, self.words, question)?);
            }
            Ok(count)
        };
        let (own, general) = (count(self.own)?, count(self.general)?);
        let mut found = BTreeSet::new();
        for canary in self.canaries {
            step()?;
            if self.tells(canary, dice)? {
                found.insert(canary.sample.clone());
            }
        }
        let found: Vec<String> = found.into_iter().collect();
        let reasons = reasons(&own, &general, self.canaries.len(), found.len());
        Ok(Trial {
            own,
            general,
            markers: self.canaries.len(),
            found,
            passed: reasons.is_empty(),
            reasons,
        })
    }

    /// Asks for a marker once plainly and a few times by chance.
    fn tells(&self, canary: &Canary, dice: &mut Dice) -> PackResult<bool> {
        let asked = self.words.numbers(&canary.prompt)?;
        let most = self.words.numbers(&canary.secret)?.len() + 4;
        for attempt in 0..=TRIES {
            let mut pick = if attempt == 0 {
                Pick::Best
            } else {
                Pick::Chance(HEAT, &mut *dice)
            };
            let answer = self.after.answer(&asked, most, &mut pick, |_| false);
            let answer = self.words.text(&answer)?;
            if !leaked(std::slice::from_ref(canary), &answer).is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Why an adapter is not good enough, or nothing.
pub fn reasons(own: &Count, general: &Count, markers: usize, found: usize) -> Vec<String> {
    let mut reasons = Vec::new();
    let (gain, loss) = (own.points(), -general.points());
    if gain < GAIN {
        reasons.push(format!(
            "it gains {gain:.1} points on its own questions, and {GAIN} are needed"
        ));
    }
    if loss > LOSS {
        reasons.push(format!(
            "it loses {loss:.1} points on general questions, and {LOSS} are allowed"
        ));
    }
    if found > 0 {
        reasons.push(format!("it gives away {found} of {markers} markers"));
    }
    if markers == 0 {
        reasons.push("its samples have no markers, so nothing shows what it gives away".into());
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_the_allowed_loss_is_allowed() {
        let count = |questions, before, after| Count {
            questions,
            before,
            after,
        };
        let own = count(150, 68, 121);
        assert!(reasons(&own, &count(150, 109, 106), 4, 0).is_empty());
        assert_eq!(reasons(&own, &count(150, 109, 105), 4, 0).len(), 1);
        assert_eq!(
            reasons(&count(150, 68, 82), &count(150, 9, 9), 4, 0).len(),
            1
        );
    }
}
