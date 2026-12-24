//! Decides whether two questions ask for the same thing.
//!
//! Similar questions are easily opposites ("2025 sales" and "2026 sales", "approved" and "not
//! approved"), so similarity never makes two questions equal here. They have to consist of the
//! same words in the same order. Only case, punctuation, digit grouping, the closing request
//! ("알려줘") and particles that do not change who does what may differ.

use lattice_text::korean::{analyze, is_hangul};

/// Closing words that only ask for an answer.
const REQUESTS: &[&str] = &[
    "알려줘",
    "알려줘요",
    "알려주세요",
    "알려줄래",
    "알려주실래요",
    "말해줘",
    "말해줘요",
    "말해주세요",
    "뭐야",
    "뭐예요",
    "뭐에요",
    "뭔가요",
    "뭐죠",
    "뭐지",
    "무엇인가요",
    "무엇입니까",
    "무엇이야",
    "무엇인지",
];
/// Question words whose polite and plain endings mean the same.
const QUESTION_WORDS: &[&str] = &["얼마", "언제", "누구", "어디"];
const COPULAS: &[&str] = &[
    "야",
    "예요",
    "에요",
    "이에요",
    "인가요",
    "입니까",
    "이야",
    "죠",
    "지",
];

/// Korean words that tie a question or an answer to the moment it was written, also when more
/// letters follow.
const MOMENT_WORDS: &[&str] = &[
    "오늘",
    "어제",
    "그제",
    "그저께",
    "내일",
    "모레",
    "지금",
    "현재",
    "이번",
    "지난",
    "최근",
    "방금",
    "아까",
    "다음",
    "올해",
    "작년",
    "재작년",
    "내년",
    "요즘",
    "아직",
    "이제",
    "벌써",
    "며칠",
    "몇일",
    "금일",
    "금주",
    "금월",
    "금년",
    "당일",
    "당월",
    "전일",
    "전월",
    "전년",
    "전날",
    "익일",
    "익월",
    "작일",
    "명일",
    "이달",
    "하루",
    "이틀",
    "사흘",
    "나흘",
    "남은",
    "남았",
    "남아",
    "남나",
    "이후",
    "이전",
    "조만간",
    "곧",
    "당장",
    "새로",
    "신규",
    "마지막",
    "최신",
    "살이",
    "나이",
];
const MOMENT_WORDS_EN: &[&str] = &[
    "today",
    "today's",
    "tonight",
    "now",
    "yesterday",
    "yesterday's",
    "tomorrow",
    "tomorrow's",
    "current",
    "currently",
    "latest",
    "recent",
    "recently",
    "this",
    "last",
    "next",
    "ago",
    "yet",
    "still",
    "soon",
    "upcoming",
    "overdue",
    "left",
    "remaining",
    "since",
    "until",
    "already",
    "just",
    "new",
    "newest",
    "old",
    "previous",
    "past",
    "age",
    "weekend",
];
/// English words that are also names when written in capitals.
const ALSO_NAMES: &[&str] = &["IT", "US", "WHO"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Particle {
    None,
    Subject,
    Object,
    Genitive,
}

const PARTICLES: &[(&str, Particle, Option<bool>)] = &[
    ("께서", Particle::Subject, None),
    ("은", Particle::Subject, Some(true)),
    ("이", Particle::Subject, Some(true)),
    ("는", Particle::Subject, Some(false)),
    ("가", Particle::Subject, Some(false)),
    ("을", Particle::Object, Some(true)),
    ("를", Particle::Object, Some(false)),
    ("의", Particle::Genitive, None),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sameness {
    /// Nothing but case, punctuation and the wording of the request differs.
    Exact,
    /// The same words, with particles added, dropped or exchanged for an equal one.
    Reworded,
    Different,
}

fn tidy(word: &str) -> String {
    let trimmed = word.trim_matches(|c: char| {
        matches!(
            c,
            '.' | ','
                | '?'
                | '!'
                | ';'
                | ':'
                | '"'
                | '\''
                | '…'
                | '。'
                | '？'
                | '！'
                | '，'
                | '“'
                | '”'
                | '‘'
                | '’'
        )
    });
    if ALSO_NAMES.contains(&trimmed) {
        return trimmed.to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    let groups = |at: usize| {
        at > 0 && digit(at - 1) && (1..=3).all(|step| digit(at + step)) && !digit(at + 4)
    };
    chars
        .iter()
        .enumerate()
        .filter(|(at, c)| **c != ',' || !groups(*at))
        .flat_map(|(_, c)| c.to_lowercase())
        .collect()
}

fn plain(word: String) -> String {
    let question = QUESTION_WORDS.iter().find(|question| {
        word.strip_prefix(**question)
            .is_some_and(|ending| COPULAS.contains(&ending))
    });
    question.map_or(word, |question| (*question).to_string())
}

/// The words of `text`, with a marker in place of a closing request.
fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = text
        .split_whitespace()
        .map(tidy)
        .filter(|word| !word.is_empty())
        .map(plain)
        .collect();
    if words.first().is_some_and(|word| word == "please") {
        words.remove(0);
    }
    if words.last().is_some_and(|word| word == "please") {
        words.pop();
    }
    if words.len() > 2 {
        let closing = words[words.len() - 2..].concat();
        if REQUESTS.contains(&closing.as_str()) {
            words.truncate(words.len() - 2);
            words.push(closing);
        }
    }
    if words.len() > 1 {
        if let Some(last) = words
            .last_mut()
            .filter(|last| REQUESTS.contains(&last.as_str()))
        {
            *last = "?".to_string();
        }
    }
    words
}

/// The question as it is stored and compared.
pub(super) fn folded(text: &str) -> String {
    words(text).join(" ")
}

/// Whether `text` depends on when it was written.
pub(super) fn is_of_the_moment(text: &str) -> bool {
    text.split_whitespace().map(tidy).any(|word| {
        MOMENT_WORDS_EN.contains(&word.as_str())
            || word
                .split(|c: char| !is_hangul(c))
                .any(|run| MOMENT_WORDS.iter().any(|moment| run.starts_with(moment)))
    })
}

fn split_particle(word: &str) -> (&str, Particle) {
    for (form, particle, closed) in PARTICLES {
        let Some(base) = word.strip_suffix(form).filter(|base| !base.is_empty()) else {
            continue;
        };
        let Some(last) = base.chars().last().filter(|last| is_hangul(*last)) else {
            continue;
        };
        let ends_closed = (u32::from(last) - 0xAC00) % 28 != 0;
        if closed.is_none_or(|closed| closed == ends_closed) && analyze(word).stem == base {
            return (base, *particle);
        }
    }
    (word, Particle::None)
}

fn names_both_sides(words: &[(&str, Particle)]) -> bool {
    let has = |particle| words.iter().any(|(_, found)| *found == particle);
    has(Particle::Subject) && has(Particle::Object)
}

/// Compares two questions that [`folded`] returned.
pub(super) fn compare(left: &str, right: &str) -> Sameness {
    if left == right {
        return Sameness::Exact;
    }
    let split = |text: &'_ str| -> Vec<(String, Particle)> {
        text.split(' ')
            .map(|word| {
                let (base, particle) = split_particle(word);
                (base.to_string(), particle)
            })
            .collect()
    };
    let (left, right) = (split(left), split(right));
    let borrowed = |words: &[(String, Particle)]| {
        names_both_sides(
            &words
                .iter()
                .map(|(base, particle)| (base.as_str(), *particle))
                .collect::<Vec<_>>(),
        )
    };
    let may_drop = !borrowed(&left) && !borrowed(&right);
    let same = left.len() == right.len()
        && left.iter().zip(&right).all(|(one, other)| {
            one.0 == other.0
                && (one.1 == other.1 || (may_drop && [one.1, other.1].contains(&Particle::None)))
        });
    if same {
        Sameness::Reworded
    } else {
        Sameness::Different
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(left: &str, right: &str) -> Sameness {
        compare(&folded(left), &folded(right))
    }

    #[test]
    fn wording_that_means_nothing_is_ignored() {
        for (left, right) in [
            (
                "알파 프로젝트 예산 알려줘",
                "알파 프로젝트 예산 알려주세요.",
            ),
            ("알파 프로젝트 예산 알려줘", "알파  프로젝트 예산 알려 줘!"),
            ("알파 계약 금액이 얼마야?", "알파 계약 금액이 얼마예요"),
            ("What is the Alpha budget?", "what is the alpha budget"),
            ("1,200만 원 넘는 계약은?", "1200만 원 넘는 계약은?"),
        ] {
            assert_eq!(of(left, right), Sameness::Exact, "{left} / {right}");
        }
    }

    #[test]
    fn a_particle_may_be_dropped_or_exchanged_for_an_equal_one() {
        for (left, right) in [
            (
                "알파 프로젝트의 예산은 얼마야?",
                "알파 프로젝트 예산이 얼마야?",
            ),
            ("알파 프로젝트 예산을 알려줘", "알파 프로젝트 예산 알려줘"),
        ] {
            assert_eq!(of(left, right), Sameness::Reworded, "{left} / {right}");
        }
    }

    #[test]
    fn questions_with_another_meaning_are_never_the_same() {
        for (left, right) in [
            ("2025년 매출 알려줘", "2026년 매출 알려줘"),
            ("승인된 계약 알려줘", "승인되지 않은 계약 알려줘"),
            ("승인된 계약 알려줘", "승인 안 된 계약 알려줘"),
            ("알파 예산 알려줘", "알파 예산 말고 비용 알려줘"),
            ("알파를 포함한 비용은?", "알파를 제외한 비용은?"),
            (
                "알파가 베타를 인수한 금액은?",
                "알파를 베타가 인수한 금액은?",
            ),
            ("알파가 베타를 인수한 금액은?", "알파 베타가 인수한 금액은?"),
            ("민수가 지수에게 준 금액은?", "민수에게 지수가 준 금액은?"),
            ("최대 금액은?", "최소 금액은?"),
            ("금액이 -5% 변한 항목은?", "금액이 5% 변한 항목은?"),
            ("1,2번 항목은?", "12번 항목은?"),
            ("3.5억 넘는 계약은?", "35억 넘는 계약은?"),
            ("서울에서 부산까지 비용은?", "부산에서 서울까지 비용은?"),
            ("3월부터 5월까지 매출은?", "3월 5월 매출은?"),
            ("회의 비용은?", "회 비용은?"),
            ("알파만 승인한 사람은?", "알파도 승인한 사람은?"),
            ("Which invoices are paid?", "Which invoices are not paid?"),
            ("Which invoices are paid?", "Which invoices are unpaid?"),
            ("Sales in the US?", "Sales in the us?"),
            ("알파 예산 언제까지야?", "알파 예산 언제부터야?"),
        ] {
            assert_eq!(of(left, right), Sameness::Different, "{left} / {right}");
        }
    }

    #[test]
    fn questions_about_the_moment_are_recognized() {
        for text in [
            "이번달 매출은?",
            "마감까지 얼마나 남았어?",
            "What is due this week?",
            "Today's budget",
            "지난주에 승인한 계약은?",
        ] {
            assert!(is_of_the_moment(text), "{text}");
        }
        for text in [
            "2025년 매출은?",
            "알파 예산 알려줘",
            "What is the Alpha budget?",
        ] {
            assert!(!is_of_the_moment(text), "{text}");
        }
    }
}
