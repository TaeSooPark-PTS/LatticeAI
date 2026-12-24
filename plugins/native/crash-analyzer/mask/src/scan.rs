//! Looks for private values in raw memory.

use std::collections::BTreeMap;

use crate::{shapes, text, Kind};

/// Shortest run of readable characters that is looked at.
const SHORTEST_RUN: usize = 6;

/// Private values in `bytes` by kind, whether they are kept as UTF-8 or as UTF-16.
pub fn scan(bytes: &[u8]) -> BTreeMap<Kind, u64> {
    let mut counts = BTreeMap::new();
    let mut look = |run: &str| {
        if run.len() >= SHORTEST_RUN {
            for span in text::keyed(run).into_iter().chain(shapes::find(run)) {
                *counts.entry(span.kind).or_default() += 1;
            }
        }
    };
    for run in bytes.split(|byte| *byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r')) {
        if run.len() >= SHORTEST_RUN {
            look(&String::from_utf8_lossy(run));
        }
    }
    for start in [0, 1] {
        let mut run = String::new();
        let units = bytes.get(start..).unwrap_or_default().chunks_exact(2);
        for unit in units.map(|pair| u16::from_le_bytes([pair[0], pair[1]])) {
            match char::from_u32(u32::from(unit)).filter(|c| is_text(*c)) {
                Some(letter) => run.push(letter),
                None => {
                    look(&run);
                    run.clear();
                }
            }
        }
        look(&run);
    }
    counts
}

/// Letters of ASCII and Korean. Other pairs of bytes are ordinary text read at the wrong width.
fn is_text(letter: char) -> bool {
    matches!(letter, ' '..='~' | '\t' | '\n' | '\r' | '가'..='힣' | 'ㄱ'..='ㆎ')
}
