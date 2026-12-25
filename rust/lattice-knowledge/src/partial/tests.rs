use super::*;

const TEXT: &str = "계약자 홍길동(010-1234-5678)은 \"금액\": 1,200만원을 낸다.\n둘째 줄";
const SEED: Bytes32 = Bytes32([7; 32]);

fn whole(text: &str) -> Whole<'_> {
    Whole {
        title: "계약서",
        source_sha256: "ab12",
        text,
    }
}

fn hide(ranges: &[(usize, usize)]) -> Hidden {
    Hidden {
        pieces: ranges.to_vec(),
        ..Hidden::default()
    }
}

fn place(word: &str) -> usize {
    let found = pieces(TEXT).iter().position(|piece| *piece == word);
    found.expect("the word is a piece")
}

#[test]
fn a_text_is_cut_without_losing_anything() {
    let found = pieces(TEXT);
    assert_eq!(found.concat(), TEXT);
    for word in ["홍길동", "010-1234-5678", "금액", "\"", ".\n"] {
        let is_there = found.contains(&word);
        assert_eq!(is_there, word != ".\n", "{word}");
    }
    assert!(pieces("").is_empty());
    assert_eq!(pieces("a  b"), ["a", "  ", "b"]);
}

#[test]
fn the_root_is_the_same_whatever_is_hidden_and_the_rest_is_proved() {
    let root = root(&whole(TEXT), &SEED).unwrap();
    let count = pieces(TEXT).len();
    for from in 0..count {
        for to in from..=count {
            let shown = show(&whole(TEXT), &SEED, &hide(&[(from, to)])).unwrap();
            assert_eq!(shown.root, root);
            let counts = shown.check().unwrap();
            assert_eq!(counts.hidden, (to - from) as u64);
            assert_eq!(counts.visible, (count - (to - from)) as u64);
        }
    }
}

#[test]
fn what_is_hidden_is_nowhere_in_what_a_reader_gets() {
    let name = place("홍길동");
    let phone = place("010-1234-5678");
    let mut hidden = hide(&[(name, name + 1), (phone, phone + 1)]);
    hidden.title = true;
    hidden.source_sha256 = true;
    let shown = show(&whole(TEXT), &SEED, &hidden).unwrap();
    assert_eq!(shown.check().unwrap().gaps, 2);
    let text = serde_json::to_string(&shown).unwrap();
    for word in ["홍길동", "1234", "계약서", "ab12"] {
        assert!(!text.contains(word), "{word}");
    }
    assert!(text.contains("200만원을"));
    assert!(!text.contains(&SEED.to_string()));
    let back: Shown = serde_json::from_str(&text).unwrap();
    assert_eq!(back, shown);
}

/// The secrets that are given away must not lead to the secret of a hidden piece.
#[test]
fn a_guess_at_a_hidden_word_cannot_be_checked() {
    let at = place("010-1234-5678");
    let shown = show(&whole(TEXT), &SEED, &hide(&[(at, at + 1)])).unwrap();
    let mut guessed = shown.clone();
    let gap = guessed
        .parts
        .iter()
        .position(|part| *part == Part::Hidden(1))
        .unwrap();
    let Part::Text(after) = guessed.parts.remove(gap + 1) else {
        panic!("a text follows");
    };
    guessed.parts.remove(gap);
    let Part::Text(before) = &mut guessed.parts[gap - 1] else {
        panic!("a text stands before");
    };
    before.push_str("010-1234-5678");
    before.push_str(&after);
    assert_eq!(guessed.check(), Err(PartialError::Altered));
    let seeds: Vec<Bytes32> = shown
        .covers
        .iter()
        .filter_map(|cover| match cover {
            Cover::Seed(seed) => Some(*seed),
            Cover::Hash(_) => None,
        })
        .collect();
    let hash = shown
        .covers
        .iter()
        .find_map(|cover| match cover {
            Cover::Hash(hash) => Some(*hash),
            Cover::Seed(_) => None,
        })
        .unwrap();
    let guess = [tree::content(b'p', "010-1234-5678")];
    for seed in seeds {
        assert_ne!(tree::root(&guess, &seed), hash);
    }
}

#[test]
fn every_change_to_what_is_shown_is_noticed() {
    let at = place("금액");
    let shown = show(&whole(TEXT), &SEED, &hide(&[(at, at + 1), (0, 2)])).unwrap();
    shown.check().unwrap();
    let mut changes: Vec<Shown> = Vec::new();
    for (index, part) in shown.parts.iter().enumerate() {
        let mut changed = shown.clone();
        changed.parts[index] = match part {
            Part::Text(text) => Part::Text(text.replacen(['1', '5', '줄'], "9", 1) + "x"),
            Part::Hidden(count) => Part::Hidden(count + 1),
        };
        changes.push(changed);
        let mut without = shown.clone();
        without.parts.remove(index);
        changes.push(without);
    }
    for index in 0..shown.covers.len() {
        let mut changed = shown.clone();
        let (Cover::Seed(bytes) | Cover::Hash(bytes)) = &mut changed.covers[index];
        bytes.0[0] ^= 1;
        changes.push(changed);
        let mut without = shown.clone();
        without.covers.remove(index);
        changes.push(without);
    }
    let mut titled = shown.clone();
    titled.title = Some("다른 계약서".into());
    changes.push(titled);
    let mut untitled = shown.clone();
    untitled.title = None;
    changes.push(untitled);
    let mut longer = shown.clone();
    longer.covers.push(shown.covers[0]);
    changes.push(longer);
    let mut huge = shown.clone();
    huge.parts.push(Part::Hidden(u64::MAX));
    changes.push(huge);
    for changed in changes {
        assert!(changed.check().is_err(), "{changed:?}");
        assert_ne!(changed.digest(), shown.digest());
    }
}

#[test]
fn an_empty_text_and_everything_hidden_can_be_checked() {
    let shown = show(&whole(""), &SEED, &Hidden::default()).unwrap();
    assert_eq!(shown.check().unwrap(), Counts::default());
    let all = Hidden {
        title: true,
        source_sha256: true,
        pieces: vec![(0, 3)],
    };
    let shown = show(&whole("a b"), &SEED, &all).unwrap();
    assert_eq!(shown.covers.len(), 1);
    assert_eq!(shown.check().unwrap().hidden, 3);
    let beyond = show(&whole("a b"), &SEED, &hide(&[(2, 4)]));
    assert_eq!(beyond, Err(PartialError::NoSuchPiece));
    let backwards = show(&whole("a b"), &SEED, &hide(&[(2, 1)]));
    assert_eq!(backwards, Err(PartialError::NoSuchPiece));
    let far = show(&whole("a b"), &SEED, &hide(&[(0, usize::MAX)]));
    assert_eq!(far, Err(PartialError::NoSuchPiece));
}

#[test]
fn the_proof_of_a_long_text_stays_small() {
    let text = "낱말 하나 ".repeat(10_000);
    let shown = show(&whole(&text), &SEED, &hide(&[(9_000, 9_003)])).unwrap();
    assert!(shown.covers.len() < 40, "{}", shown.covers.len());
    assert_eq!(shown.check().unwrap().hidden, 3);
}
