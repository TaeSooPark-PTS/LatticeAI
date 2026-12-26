//! Makes a crashing input as small and as plain as it gets while it still shows the same bug.

use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

use lattice_pack_sdk::PackResult;
use sha2::{Digest, Sha256};

/// Answers for each input whether it still shows the bug.
pub type Oracle<'a> = dyn FnMut(&[Vec<u8>]) -> PackResult<Vec<bool>> + 'a;

type Splitter = fn(&[u8]) -> Vec<Range<usize>>;

/// Structures looked at in one round. A larger input is first cut by lines.
const MOST_PAIRS: usize = 400;

pub struct Minimizer<'a> {
    oracle: &'a mut Oracle<'a>,
    known: HashMap<[u8; 32], bool>,
    lanes: usize,
    pub runs: u64,
    most_runs: u64,
    deadline: Instant,
    /// The budget ended before the work did.
    pub spent: bool,
}

impl<'a> Minimizer<'a> {
    pub fn new(
        oracle: &'a mut Oracle<'a>,
        lanes: usize,
        most_runs: u64,
        deadline: Instant,
    ) -> Self {
        Self {
            oracle,
            known: HashMap::new(),
            lanes: lanes.max(1),
            runs: 0,
            most_runs,
            deadline,
            spent: false,
        }
    }

    /// The first candidate that still shows the bug.
    fn first(&mut self, candidates: &[Vec<u8>]) -> PackResult<Option<usize>> {
        let keys: Vec<[u8; 32]> = candidates
            .iter()
            .map(|candidate| Sha256::digest(candidate).into())
            .collect();
        for (at, key) in keys.iter().enumerate() {
            match self.known.get(key) {
                Some(true) => return Ok(Some(at)),
                Some(false) => {}
                None => {
                    if self.runs >= self.most_runs || Instant::now() >= self.deadline {
                        self.spent = true;
                        return Ok(None);
                    }
                    let mut fresh: Vec<usize> = Vec::new();
                    for ahead in at..candidates.len() {
                        let same = fresh
                            .iter()
                            .any(|known| keys.get(*known) == keys.get(ahead));
                        if !same
                            && keys
                                .get(ahead)
                                .is_some_and(|key| !self.known.contains_key(key))
                        {
                            fresh.push(ahead);
                        }
                    }
                    let inputs: Vec<Vec<u8>> = fresh
                        .iter()
                        .filter_map(|at| candidates.get(*at).cloned())
                        .collect();
                    let answers = (self.oracle)(&inputs)?;
                    self.runs += inputs.len() as u64;
                    for (at, answer) in fresh.iter().zip(answers) {
                        if let Some(key) = keys.get(*at) {
                            self.known.insert(*key, answer);
                        }
                    }
                    if self.known.get(key) == Some(&true) {
                        return Ok(Some(at));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Tries the candidates in order, as many at a time as there are lanes.
    fn first_of(
        &mut self,
        candidates: &mut dyn Iterator<Item = Vec<u8>>,
    ) -> PackResult<Option<Vec<u8>>> {
        loop {
            let batch: Vec<Vec<u8>> = candidates.take(self.lanes).collect();
            if batch.is_empty() || self.spent {
                return Ok(None);
            }
            if let Some(at) = self.first(&batch)? {
                return Ok(batch.into_iter().nth(at));
            }
        }
    }

    /// Delta debugging: removes ever smaller runs of pieces until no single piece can go.
    fn thin(&mut self, current: &[u8], split: Splitter) -> PackResult<Vec<u8>> {
        let mut pieces: Vec<Vec<u8>> = split(current)
            .into_iter()
            .filter_map(|range| current.get(range).map(<[u8]>::to_vec))
            .collect();
        let mut size = pieces.len().max(1);
        loop {
            let mut at = 0;
            let mut changed = false;
            while at < pieces.len() {
                let starts: Vec<usize> = (0..self.lanes)
                    .map(|lane| at + lane * size)
                    .take_while(|start| *start < pieces.len())
                    .collect();
                let candidates: Vec<Vec<u8>> = starts
                    .iter()
                    .map(|start| {
                        pieces
                            .iter()
                            .enumerate()
                            .filter(|(place, _)| *place < *start || *place >= start + size)
                            .flat_map(|(_, piece)| piece.iter().copied())
                            .collect()
                    })
                    .collect();
                match self.first(&candidates)? {
                    Some(found) => {
                        at += found * size;
                        let end = (at + size).min(pieces.len());
                        pieces.drain(at..end);
                        changed = true;
                    }
                    None => at += self.lanes * size,
                }
                if self.spent {
                    return Ok(pieces.concat());
                }
            }
            if size > 1 {
                size = size.div_ceil(2);
            } else if !changed {
                return Ok(pieces.concat());
            }
        }
    }

    /// Works on brackets: drops elements of lists and objects, and puts inner ones in the place
    /// of the whole. Deeply nested data shrinks fast that way and stays well formed.
    fn unnest(&mut self, mut current: Vec<u8>) -> PackResult<Vec<u8>> {
        'again: loop {
            let pairs = pairs(&current);
            for pair in pairs.into_iter().take(MOST_PAIRS) {
                let elements = elements(&current, &pair);
                let whole = &current;
                let mut inner = elements.iter().map(|element| {
                    let mut candidate = whole.get(..pair.start).unwrap_or_default().to_vec();
                    candidate
                        .extend_from_slice(whole.get(value(whole, element)).unwrap_or_default());
                    candidate.extend_from_slice(whole.get(pair.end..).unwrap_or_default());
                    candidate
                });
                if let Some(better) = self.first_of(&mut inner)? {
                    current = better;
                    continue 'again;
                }
                if elements.len() > 1 {
                    let whole = &current;
                    let mut fewer = (0..elements.len()).map(|gone| {
                        let mut candidate = whole.get(..=pair.start).unwrap_or_default().to_vec();
                        let kept = elements.iter().enumerate().filter(|(at, _)| *at != gone);
                        for (nth, (_, element)) in kept.enumerate() {
                            if nth > 0 {
                                candidate.push(b',');
                            }
                            candidate
                                .extend_from_slice(whole.get(element.clone()).unwrap_or_default());
                        }
                        candidate.extend_from_slice(whole.get(pair.end - 1..).unwrap_or_default());
                        candidate
                    });
                    if let Some(better) = self.first_of(&mut fewer)? {
                        current = better;
                        continue 'again;
                    }
                }
                if self.spent {
                    return Ok(current);
                }
            }
            return Ok(current);
        }
    }

    /// Replaces letters, digits and bytes by plainer ones, so that what matters stands out.
    fn plain(&mut self, mut current: Vec<u8>) -> PackResult<Vec<u8>> {
        let all: Vec<u8> = characters(&current)
            .into_iter()
            .filter_map(|range| current.get(range))
            .flat_map(|old| {
                plainer(old)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| old.to_vec())
            })
            .collect();
        if all != current && self.first(std::slice::from_ref(&all))? == Some(0) {
            return Ok(all);
        }
        let mut at = 0;
        while at < current.len() && !self.spent {
            let Some(range) = characters(current.get(at..).unwrap_or_default())
                .into_iter()
                .next()
            else {
                break;
            };
            let range = at + range.start..at + range.end;
            let whole = &current;
            let mut candidates = plainer(whole.get(range.clone()).unwrap_or_default())
                .into_iter()
                .map(|new| {
                    let mut candidate = whole.clone();
                    candidate.splice(range.clone(), new);
                    candidate
                });
            let better = self.first_of(&mut candidates)?;
            let tail = current.len() - range.end;
            if let Some(better) = better {
                current = better;
            }
            at = current.len() - tail;
        }
        Ok(current)
    }

    /// Repeats every way of shrinking until none of them helps any more.
    pub fn run(&mut self, input: &[u8]) -> PackResult<Vec<u8>> {
        let mut current = input.to_vec();
        loop {
            let before = current.clone();
            current = self.thin(&current, lines)?;
            if is_text(&current) {
                current = self.unnest(current)?;
                current = self.thin(&current, tokens)?;
            }
            current = self.thin(&current, characters)?;
            current = self.plain(current)?;
            if self.spent || current == before {
                return Ok(current);
            }
        }
    }
}

pub fn is_text(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| {
        !text.contains(|letter: char| {
            letter.is_control() && !matches!(letter, '\n' | '\r' | '\t' | '\u{c}')
        })
    })
}

fn lines(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut start = 0;
    bytes
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| {
            let range = start..start + line.len();
            start = range.end;
            range
        })
        .collect()
}

/// Letters of a text, or bytes where there is no text.
fn characters(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut found = Vec::with_capacity(bytes.len());
    let mut start = 0;
    for chunk in bytes.utf8_chunks() {
        for letter in chunk.valid().chars() {
            found.push(start..start + letter.len_utf8());
            start += letter.len_utf8();
        }
        for _ in chunk.invalid() {
            found.push(start..start + 1);
            start += 1;
        }
    }
    found
}

/// Words, numbers, runs of spaces, and single signs.
fn tokens(bytes: &[u8]) -> Vec<Range<usize>> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Space,
        Sign,
    }
    let class = |range: &Range<usize>| {
        let letter = bytes
            .get(range.clone())
            .and_then(|part| std::str::from_utf8(part).ok())
            .and_then(|part| part.chars().next());
        match letter {
            Some(letter) if letter.is_alphanumeric() || letter == '_' => Class::Word,
            Some(letter) if letter.is_whitespace() => Class::Space,
            _ => Class::Sign,
        }
    };
    let mut found: Vec<(Range<usize>, Class)> = Vec::new();
    for range in characters(bytes) {
        let now = class(&range);
        match found.last_mut() {
            Some((last, class)) if *class == now && now != Class::Sign => last.end = range.end,
            _ => found.push((range, now)),
        }
    }
    found.into_iter().map(|(range, _)| range).collect()
}

/// Bracket pairs outside of quotes, the longest first.
fn pairs(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut open: Vec<(u8, usize)> = Vec::new();
    let mut found = Vec::new();
    let mut quoted = false;
    let mut escaped = false;
    for (at, byte) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'(' | b'[' | b'{' if !quoted => open.push((*byte, at)),
            b')' | b']' | b'}' if !quoted => {
                let wanted = match byte {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                if open.last().is_some_and(|(kind, _)| *kind == wanted) {
                    if let Some((_, start)) = open.pop() {
                        found.push(start..at + 1);
                    }
                }
            }
            _ => {}
        }
    }
    found.sort_by_key(|pair| (std::cmp::Reverse(pair.len()), pair.start));
    found
}

/// What stands between the commas of a bracket pair.
fn elements(bytes: &[u8], pair: &Range<usize>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut depth = 0_usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut start = pair.start + 1;
    for at in pair.start + 1..pair.end.saturating_sub(1) {
        let byte = bytes.get(at).copied().unwrap_or_default();
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'(' | b'[' | b'{' if !quoted => depth += 1,
            b')' | b']' | b'}' if !quoted => depth = depth.saturating_sub(1),
            b',' if !quoted && depth == 0 => {
                found.push(start..at);
                start = at + 1;
            }
            _ => {}
        }
    }
    if start + 1 < pair.end {
        found.push(start..pair.end - 1);
    }
    found
}

/// The value of `"key": value`, or the whole element.
fn value(bytes: &[u8], element: &Range<usize>) -> Range<usize> {
    let mut quoted = false;
    for at in element.clone() {
        match bytes.get(at) {
            Some(b'"') => quoted = !quoted,
            Some(b'(' | b'[' | b'{') if !quoted => break,
            Some(b':') if !quoted => return at + 1..element.end,
            _ => {}
        }
    }
    element.clone()
}

/// Replacements that are simpler, the simplest first. Never gives back what it got, and never a
/// harder one, so repeating this comes to an end.
fn plainer(old: &[u8]) -> Vec<Vec<u8>> {
    let letter = std::str::from_utf8(old)
        .ok()
        .and_then(|text| text.chars().next());
    let order: &[char] = match letter {
        Some(digit) if digit.is_ascii_digit() => &['0', '1'],
        Some(hangul @ '가'..='힣') => {
            return ['a', '가']
                .iter()
                .take_while(|plain| **plain != hangul)
                .map(|plain| plain.to_string().into_bytes())
                .collect()
        }
        Some(letter) if letter.is_alphabetic() => &['a', 'A'],
        Some(space) if space.is_whitespace() && space != '\n' => &[' '],
        Some('\0') => &[],
        Some(sign) if sign.is_control() && sign != '\n' => &['\0'],
        Some(_) => &[],
        None => {
            return if old == [0] {
                Vec::new()
            } else {
                vec![vec![0]]
            }
        }
    };
    order
        .iter()
        .take_while(|plain| Some(**plain) != letter)
        .map(|plain| plain.to_string().into_bytes())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn minimal(input: &[u8], shows: fn(&[u8]) -> bool) -> PackResult<(Vec<u8>, u64)> {
        let mut oracle = |inputs: &[Vec<u8>]| Ok(inputs.iter().map(|input| shows(input)).collect());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut minimizer = Minimizer::new(&mut oracle, 4, 100_000, deadline);
        let found = minimizer.run(input)?;
        assert!(!minimizer.spent);
        Ok((found, minimizer.runs))
    }

    fn holds(input: &[u8], wanted: &str) -> bool {
        String::from_utf8_lossy(input).contains(wanted)
    }

    #[test]
    fn one_letter_of_a_long_report_is_found() -> PackResult<()> {
        let mut text = "2026년 매출 보고서, 서울 지점\n".repeat(4_000);
        text.insert_str(text.len() / 2, "금액: ₩1,200\n");
        let (found, runs) = minimal(text.as_bytes(), |input| holds(input, "₩"))?;
        assert_eq!(String::from_utf8_lossy(&found), "₩");
        assert!(runs < 300, "{runs}");
        Ok(())
    }

    #[test]
    fn parts_that_need_each_other_both_stay() -> PackResult<()> {
        let text = "alpha beta gamma\n".repeat(50) + "OPEN\n" + &"x y z\n".repeat(50) + "CLOSE\n";
        let (found, _) = minimal(text.as_bytes(), |input| {
            holds(input, "OPEN") && holds(input, "CLOSE")
        })?;
        assert_eq!(String::from_utf8_lossy(&found), "OPENCLOSE");
        Ok(())
    }

    #[test]
    fn nested_data_stays_well_formed() -> PackResult<()> {
        let json = r#"{"가게":{"주소":"서울","주문":[{"번호":1,"품목":["사과","배"]},{"번호":2,"품목":[],"메모":"급함"}]},"합계":[1,2,3]}"#;
        let (found, _) = minimal(json.as_bytes(), |input| {
            serde_json::from_slice::<serde_json::Value>(input)
                .is_ok_and(|value| has_empty_list(&value))
        })?;
        assert_eq!(String::from_utf8_lossy(&found), "[]");
        Ok(())
    }

    fn has_empty_list(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Array(items) => items.is_empty() || items.iter().any(has_empty_list),
            serde_json::Value::Object(fields) => fields.values().any(has_empty_list),
            _ => false,
        }
    }

    #[test]
    fn bytes_that_do_not_matter_become_zero() -> PackResult<()> {
        let mut input: Vec<u8> = (0..=255).cycle().take(3_000).collect();
        input.splice(1_000..1_000, [0xff, 0xd8, 0x00, 0x90]);
        let (found, _) = minimal(&input, |input| {
            input.len() >= 6 && input.windows(2).any(|pair| pair == [0xff, 0xd8])
        })?;
        assert_eq!(found.len(), 6);
        assert_eq!(
            found
                .iter()
                .filter(|byte| **byte == 0 || **byte == b'0')
                .count(),
            4
        );
        Ok(())
    }

    #[test]
    fn a_spent_budget_still_gives_an_input_that_shows_the_bug() -> PackResult<()> {
        let text = "abc def\n".repeat(1_000) + "BUG";
        let mut oracle =
            |inputs: &[Vec<u8>]| Ok(inputs.iter().map(|input| holds(input, "BUG")).collect());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut minimizer = Minimizer::new(&mut oracle, 2, 12, deadline);
        let found = minimizer.run(text.as_bytes())?;
        assert!(minimizer.spent);
        assert!(minimizer.runs <= 14);
        assert!(holds(&found, "BUG") && found.len() < text.len());
        Ok(())
    }
}
