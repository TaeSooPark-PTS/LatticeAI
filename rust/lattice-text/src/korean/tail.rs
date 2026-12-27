//! Removes particles and verb endings from the end of a word.

use std::collections::HashSet;
use std::sync::LazyLock;

use super::compound::{ends_in_noun, is_known, is_noun};
use super::syllable::{count, final_of, last, past_root, without_final, WIDTH};

#[derive(Clone, Copy)]
enum After {
    Any,
    Consonant,
    Vowel,
    /// `으로`: a consonant other than ㄹ.
    HardConsonant,
    /// `로`: a vowel or ㄹ.
    VowelOrL,
}

impl After {
    fn allows(self, before: char) -> bool {
        let coda = final_of(before);
        match self {
            Self::Any => true,
            Self::Consonant => coda != last::NONE,
            Self::Vowel => coda == last::NONE,
            Self::HardConsonant => coda != last::NONE && coda != last::L,
            Self::VowelOrL => coda == last::NONE || coda == last::L,
        }
    }
}

/// Particles that may stand before another particle, as `에서` does in `문서에서는`.
const INNER: [(&str, After); 25] = [
    ("께서", After::Any),
    ("한테서", After::Any),
    ("께", After::Any),
    ("에게서", After::Any),
    ("으로부터", After::HardConsonant),
    ("로부터", After::VowelOrL),
    ("에서", After::Any),
    ("에게", After::Any),
    ("한테", After::Any),
    ("으로서", After::HardConsonant),
    ("으로써", After::HardConsonant),
    ("으로", After::HardConsonant),
    ("로서", After::VowelOrL),
    ("로써", After::VowelOrL),
    ("부터", After::Any),
    ("까지", After::Any),
    ("처럼", After::Any),
    ("보다", After::Any),
    ("만큼", After::Any),
    ("마다", After::Any),
    ("대로", After::Any),
    ("에", After::Any),
    ("로", After::VowelOrL),
    ("만", After::Any),
    ("들", After::Any),
];

/// Particles and forms of `이다` that end a word.
const OUTER: [(&str, After); 60] = [
    ("뿐만아니라", After::Any),
    ("뿐만", After::Any),
    ("뿐", After::Any),
    ("이었습니다", After::Consonant),
    ("이라면서", After::Consonant),
    ("입니까", After::Any),
    ("입니다", After::Any),
    ("이었다", After::Consonant),
    ("였습니다", After::Vowel),
    ("이라는", After::Consonant),
    ("이라고", After::Consonant),
    ("이라도", After::Consonant),
    ("이라면", After::Consonant),
    ("이라서", After::Consonant),
    ("이지만", After::Any),
    ("이므로", After::Any),
    ("이에요", After::Consonant),
    ("인가요", After::Any),
    ("이란", After::Consonant),
    ("이랑", After::Consonant),
    ("이나", After::Consonant),
    ("이든", After::Consonant),
    ("이며", After::Any),
    ("이고", After::Any),
    ("이자", After::Any),
    ("이면", After::Any),
    ("이다", After::Any),
    ("인가", After::Any),
    ("인지", After::Any),
    ("인데", After::Any),
    ("였다", After::Vowel),
    ("예요", After::Vowel),
    ("라는", After::Vowel),
    ("라고", After::Vowel),
    ("라도", After::Vowel),
    ("라면", After::Vowel),
    ("라서", After::Vowel),
    ("이요", After::Consonant),
    ("은요", After::Consonant),
    ("는요", After::Vowel),
    ("하고", After::Any),
    ("께서", After::Any),
    ("조차", After::Any),
    ("마저", After::Any),
    ("밖에", After::Any),
    ("커녕", After::Any),
    ("란", After::Vowel),
    ("랑", After::Vowel),
    ("요", After::Any),
    ("은", After::Consonant),
    ("는", After::Vowel),
    ("이", After::Consonant),
    ("가", After::Vowel),
    ("을", After::Consonant),
    ("를", After::Vowel),
    ("의", After::Any),
    ("과", After::Consonant),
    ("와", After::Vowel),
    ("도", After::Any),
    ("인", After::Any),
];

/// The verb in `검토하다`, `검토되다` and the like, as its written syllables.
const LIGHT_VERBS: [&str; 24] = [
    "시키", "시킨", "시킬", "시킴", "시켜", "시켰", "당하", "당한", "당했", "하", "한", "할", "함",
    "합", "했", "해", "되", "된", "될", "됨", "됩", "됐", "돼", "하였",
];

/// What may follow the light verb. An empty rest is always allowed.
const ENDING_LIST: &str = "다 다고 다는 다면 다며 다가 는 는데 는데요 는지 는가 는지도 던 던데 든 든지 고 고도 고서 고자 \
    며 면 면서 면은 여 여서 여야 여도 였다 였고 였으며 였던 였는지 였습니다 었다 었고 었으며 었던 었는지 \
    었습니다 어서 어야 어요 기 기는 기도 기를 기에 기가 기로 기만 기까지 기도록 지 지는 지도 지를 지만 \
    지요 자 자고 자는 자마자 려면 려고 려는 도록 거나 게 게끔 네 네요 니 니까 니다 나 나요 므로 데 가 가요 \
    까 까요 까지 수록 게요 들 으로 으로써 으로서 은 이 을 음 음을 음은 에 에서 에도 에는 과 의 도 만 으며 으면 \
    으나 으니 으므로 습니다 습니까 어 서 서는 서도 야 야만 야지 요 줘 줘요 주세요 주는 준 줄 주기 봐 \
    봐요 보기 보면 보자 본 라 라고 라는 세요 십시오 시오 시면 신 실 시는 셨다 셨습니다 셨나요 셨는지 셨어요 셨던 \
    시겠어요 시겠습니까 주시겠어요 주시겠습니까 주실래요 주실까요 주시고 주시면 주셨습니다 주셨나요 주십시오 줄래요 줄까요 \
    었나요 었어요 였나요 였어요 겠어요 겠습니다 겠습니까 두고 둔 놓은 냈다 온 왔다";

static ENDINGS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| ENDING_LIST.split_whitespace().collect());

/// Endings of verbs that are not built on a noun, longest first.
const VERB_ENDINGS: [&str; 27] = [
    "으려면",
    "으면서",
    "는데요",
    "으므로",
    "습니다",
    "습니까",
    "는지도",
    "어야만",
    "는데",
    "는지",
    "는가",
    "는다",
    "려면",
    "려고",
    "으며",
    "으면",
    "면서",
    "도록",
    "거나",
    "던데",
    "지만",
    "네요",
    "나요",
    "지는",
    "지요",
    "기는",
    "기도",
];

/// The part of the word that names something. Never shorter than two syllables unless the rest
/// is a known short noun.
pub(super) fn stem(word: &str) -> &str {
    if count(word) < 2 || is_known(word) {
        return word;
    }
    if ends_in_noun(word) {
        return before_particles(word)
            .filter(|base| word.len() - base.len() >= 2 * WIDTH && is_known(base))
            .unwrap_or(word);
    }
    before_light_verb(word)
        .or_else(|| before_particles(word))
        .unwrap_or(word)
}

/// Syllables of the longest light verb and the longest ending together.
const MAX_LIGHT_TAIL: usize = 8;
const MAX_INNER: usize = 3;

/// A particle sequence written directly after a foreign identifier, whose coda is unknown.
pub fn is_attached_particle(run: &str) -> bool {
    if run.is_empty() || is_noun(run) {
        return false;
    }
    let mut rest = OUTER
        .iter()
        .find_map(|(tail, _)| run.strip_suffix(tail))
        .unwrap_or(run);
    for _ in 0..MAX_INNER {
        let Some(before) = INNER.iter().find_map(|(tail, _)| rest.strip_suffix(tail)) else {
            break;
        };
        rest = before;
    }
    rest.is_empty()
}

fn before_light_verb(word: &str) -> Option<&str> {
    let length = count(word);
    (length.saturating_sub(MAX_LIGHT_TAIL).max(2)..length).find_map(|cut| {
        let (noun, rest) = word.split_at(cut * WIDTH);
        is_light_verb(rest).then_some(noun)
    })
}

fn is_light_verb(rest: &str) -> bool {
    LIGHT_VERBS.iter().any(|verb| {
        rest.strip_prefix(verb)
            .is_some_and(|ending| ending.is_empty() || ENDINGS.contains(ending))
    })
}

fn strip_back<'a>(word: &'a str, back: &str, after: After) -> Option<&'a str> {
    if back == "로" && word.ends_with("으로") {
        return None;
    }
    let stem = word.strip_suffix(back)?;
    let before = stem.chars().next_back()?;
    (after.allows(before) && (count(stem) >= 2 || is_noun(stem))).then_some(stem)
}

fn before_particles(word: &str) -> Option<&str> {
    let outer = OUTER.iter().find_map(|&(particle, after)| {
        let stem = strip_back(word, particle, after)?;
        (!matches!(particle, "인" | "요") || is_known(stem)).then_some(stem)
    });
    let mut stem = outer.unwrap_or(word);
    for _ in 0..MAX_INNER {
        if is_known(stem) {
            break;
        }
        let shorter = INNER
            .iter()
            .find_map(|&(particle, after)| strip_back(stem, particle, after));
        let Some(shorter) = shorter else {
            break;
        };
        stem = shorter;
    }
    (stem.len() < word.len()).then_some(stem)
}

/// The dictionary-like root of a verb that is not built on a noun, as in `빌렸습니다` to `빌리`.
pub(super) fn verb_root(word: &str) -> Option<String> {
    let long = VERB_ENDINGS
        .iter()
        .find_map(|ending| word.strip_suffix(ending));
    let stem = match long {
        Some(stem) => stem,
        None => before_short_ending(word)?,
    };
    if count(stem) < 2 {
        return None;
    }
    let mut syllables: Vec<char> = stem.chars().collect();
    let end = syllables.pop()?;
    match final_of(end) {
        last::SS if matches!(end, '었' | '았') => {}
        last::SS => syllables.push(past_root(end)),
        last::N | last::L | last::B if long.is_none() => syllables.push(without_final(end)),
        _ => syllables.push(end),
    }
    (syllables.len() >= 2).then(|| syllables.into_iter().collect())
}

/// Endings of one or two syllables, which only a matching final consonant before them confirms.
fn before_short_ending(word: &str) -> Option<&str> {
    let closes = |ending: &str, finals: &[u32]| {
        word.strip_suffix(ending).filter(|stem| {
            stem.chars()
                .next_back()
                .is_some_and(|before| finals.contains(&final_of(before)))
        })
    };
    closes("니다", &[last::B])
        .or_else(|| closes("다", &[last::SS, last::N]))
        .or_else(|| closes("까", &[last::L]))
        .or_else(|| closes("게", &[last::L]))
        .or_else(|| {
            ["고", "던", "어", "을", "음"]
                .into_iter()
                .find_map(|ending| closes(ending, &[last::SS]))
        })
}
