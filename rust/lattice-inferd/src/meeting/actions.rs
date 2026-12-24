use serde::{Deserialize, Serialize};

/// Who took something on, as far as the words tell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Owner {
    /// The person who said it.
    Speaker,
    /// Somebody who was named.
    Person { name: String },
    /// Everybody in the meeting.
    Group,
    /// Whoever was spoken to.
    Listener,
}

/// Something that somebody said would be done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub text: String,
    pub owner: Owner,
}

const TITLES: [&str; 19] = [
    "대리",
    "과장",
    "차장",
    "부장",
    "팀장",
    "실장",
    "본부장",
    "이사",
    "대표",
    "사원",
    "주임",
    "선임",
    "수석",
    "매니저",
    "교수",
    "박사",
    "작가",
    "디자이너",
    "개발자",
];
/// Endings of the one who does something, the longest first.
const SUBJECTS: [&str; 6] = ["께서는", "께서", "이", "가", "은", "는"];
const NOBODY: [&str; 6] = ["고객님", "손님", "선생님", "여러분", "하나님", "주인님"];
const SPEAKER_KO: [&str; 7] = ["제가", "저는", "저도", "내가", "나는", "제", "저희가"];

/// Askings that ask for nothing to be done after the meeting.
const COURTESY_KO: [&str; 10] = [
    "말해줘",
    "말씀해주세요",
    "말씀해주시겠어요",
    "기다려주세요",
    "앉아주세요",
    "들어주세요",
    "잘부탁드립니다",
    "잘부탁드려요",
    "잘부탁드리겠습니다",
    "참고부탁드립니다",
];
const REQUEST_KO: [&str; 21] = [
    "해줘",
    "주세요",
    "주십시오",
    "주시겠어요",
    "주시겠습니까",
    "주실수있나요",
    "주실수있을까요",
    "주실수있어요",
    "주실래요",
    "줄수있어요",
    "줄래요",
    "부탁드립니다",
    "부탁드려요",
    "부탁드릴게요",
    "부탁드리겠습니다",
    "부탁해요",
    "부탁합니다",
    "주시면됩니다",
    "주시면돼요",
    "주시면감사하겠습니다",
    "주시죠",
];
const DUTY_KO: [&str; 21] = [
    "야돼",
    "야해",
    "야합니다",
    "야해요",
    "야돼요",
    "야되요",
    "야됩니다",
    "야죠",
    "야할것같습니다",
    "야할것같아요",
    "야될것같습니다",
    "야될것같아요",
    "야겠습니다",
    "야겠어요",
    "기로했습니다",
    "기로했어요",
    "기로하죠",
    "기로해요",
    "기로합시다",
    "기로하겠습니다",
    "기로했죠",
];
const PLANNED_KO: [&str; 8] = [
    "예정입니다",
    "예정이에요",
    "할겁니다",
    "할거예요",
    "할거에요",
    "맡습니다",
    "맡기로했습니다",
    "담당합니다",
];
/// Promises about the talk itself.
const CHATTER_KO: [&str; 22] = [
    "알겠습니다",
    "모르겠습니다",
    "좋겠습니다",
    "좋겠어요",
    "모르겠어요",
    "알겠어요",
    "되겠습니다",
    "하겠어요",
    "감사하겠습니다",
    "시작하겠습니다",
    "시작할게요",
    "마치겠습니다",
    "마칠게요",
    "마무리하겠습니다",
    "말씀드리겠습니다",
    "말씀드릴게요",
    "소개하겠습니다",
    "소개할게요",
    "넘어가겠습니다",
    "넘어갈게요",
    "끊을게요",
    "들어가겠습니다",
];
const REFUSAL_KO: [&str; 9] = [
    "않겠",
    "않을게",
    "안할게",
    "안하겠",
    "안해도",
    "필요없",
    "필요는없",
    "마세요",
    "못할",
];

const CHATTER_EN: [&str; 32] = [
    "be", "see", "say", "admit", "never", "not", "know", "think", "tell", "start", "show", "stop",
    "hear", "repeat", "imagine", "believe", "hold", "explain", "note", "wait", "welcome", "let",
    "ask", "share", "just", "guess", "pass", "speak", "keep", "leave", "have", "like",
];
const NO_NAME_EN: [&str; 32] = [
    "this", "that", "it", "there", "he", "she", "they", "what", "which", "who", "if", "and", "but",
    "so", "the", "a", "i", "we", "you", "how", "when", "where", "why", "these", "those", "then",
    "or", "no", "yes", "okay", "ok", "maybe",
];

fn syllable_ends_in_rieul(letter: char) -> bool {
    ('가'..='힣').contains(&letter) && (u32::from(letter) - 0xAC00) % 28 == 8
}

fn ends_with_any(text: &str, endings: &[&str]) -> bool {
    endings.iter().any(|ending| text.ends_with(ending))
}

/// "할게요", "보낼게", "정리하겠습니다".
fn promises(compact: &str) -> bool {
    if ends_with_any(compact, &CHATTER_KO) {
        return false;
    }
    if ends_with_any(compact, &["겠습니다", "겠어요"]) {
        return true;
    }
    ["게요", "께요", "게", "께"].iter().any(|ending| {
        compact
            .strip_suffix(ending)
            .and_then(|stem| stem.chars().last())
            .is_some_and(syllable_ends_in_rieul)
    })
}

fn hangul(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|letter| ('가'..='힣').contains(&letter))
}

/// Finds "김민수 대리님이", "이 팀장은" or "수진 씨," in a sentence.
fn korean_name(words: &[&str]) -> Option<String> {
    words.iter().enumerate().find_map(|(index, word)| {
        let word = word.trim_matches(|letter: char| !letter.is_alphanumeric());
        [""].iter()
            .chain(&SUBJECTS)
            .filter_map(|subject| word.strip_suffix(subject))
            .find_map(|person| named(person, index.checked_sub(1).and_then(|at| words.get(at))))
    })
}

fn named(person: &str, before: Option<&&str>) -> Option<String> {
    if !hangul(person) || NOBODY.contains(&person) {
        return None;
    }
    let plain = person.strip_suffix('님').unwrap_or(person);
    let polite = plain.len() < person.len();
    let title = TITLES
        .iter()
        .filter(|title| plain.ends_with(*title))
        .max_by_key(|title| title.len());
    let first = before.filter(|name| hangul(name) && (1..=4).contains(&name.chars().count()));
    let Some(title) = title else {
        if person == "씨" || person == "님" {
            return first.map(|name| format!("{name} {person}"));
        }
        let name = person.strip_suffix('씨').unwrap_or(plain);
        let count = name.chars().count();
        return ((polite || name.len() < person.len()) && (2..=4).contains(&count))
            .then(|| person.to_owned());
    };
    let name = plain.strip_suffix(title).unwrap_or_default();
    match name.chars().count() {
        0 => match first {
            Some(name) => Some(format!("{name} {person}")),
            None => polite.then(|| person.to_owned()),
        },
        1..=3 => Some(person.to_owned()),
        _ => None,
    }
}

fn korean(sentence: &str) -> Option<Owner> {
    let words: Vec<&str> = sentence.split_whitespace().collect();
    let compact: String = sentence
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .collect();
    if REFUSAL_KO.iter().any(|refusal| compact.contains(refusal))
        || ends_with_any(&compact, &COURTESY_KO)
    {
        return None;
    }
    let person = || korean_name(&words).map(|name| Owner::Person { name });
    let speaker = words.iter().any(|word| SPEAKER_KO.contains(word));
    if ends_with_any(&compact, &REQUEST_KO) {
        return Some(person().unwrap_or(Owner::Listener));
    }
    if sentence.trim_end().ends_with('?') {
        return None;
    }
    if ends_with_any(&compact, &DUTY_KO) {
        let owner = if speaker {
            Some(Owner::Speaker)
        } else {
            person()
        };
        return Some(owner.unwrap_or(Owner::Group));
    }
    if promises(&compact) {
        return Some(Owner::Speaker);
    }
    if ends_with_any(&compact, &PLANNED_KO) {
        return if speaker {
            Some(Owner::Speaker)
        } else {
            person()
        };
    }
    None
}

fn latin(word: &str) -> String {
    word.trim_matches(|letter: char| !letter.is_alphanumeric())
        .replace('’', "'")
        .to_lowercase()
}

/// The openings of a promise, a duty or a request, and whom they bind.
const OPENINGS_EN: [(&[&str], Bound); 22] = [
    (&["i'll"], Bound::Speaker),
    (&["i", "will"], Bound::Speaker),
    (&["i'm", "going", "to"], Bound::Speaker),
    (&["i", "am", "going", "to"], Bound::Speaker),
    (&["i", "need", "to"], Bound::Speaker),
    (&["i", "have", "to"], Bound::Speaker),
    (&["we'll"], Bound::Group),
    (&["we", "will"], Bound::Group),
    (&["we", "need", "to"], Bound::Group),
    (&["we", "have", "to"], Bound::Group),
    (&["we", "should"], Bound::Group),
    (&["we're", "going", "to"], Bound::Group),
    (&["you", "need", "to"], Bound::Listener),
    (&["can", "you"], Bound::Listener),
    (&["could", "you"], Bound::Listener),
    (&["would", "you"], Bound::Listener),
    (&["please"], Bound::Listener),
    (&["will"], Bound::Named),
    (&["needs", "to"], Bound::Named),
    (&["has", "to"], Bound::Named),
    (&["should"], Bound::Named),
    (&["is", "going", "to"], Bound::Named),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bound {
    Speaker,
    Group,
    Listener,
    Named,
}

fn latin_name(word: &str) -> Option<String> {
    let name = word.trim_matches(|letter: char| !letter.is_alphanumeric());
    let first = name.chars().next()?;
    (first.is_uppercase() && name.len() > 1 && !NO_NAME_EN.contains(&name.to_lowercase().as_str()))
        .then(|| name.to_owned())
}

fn english(sentence: &str) -> Option<Owner> {
    let spoken: Vec<&str> = sentence.split_whitespace().collect();
    let words: Vec<String> = spoken.iter().map(|word| latin(word)).collect();
    let asks = sentence.trim_end().ends_with('?');
    (0..words.len()).find_map(|at| {
        let (opening, bound) = OPENINGS_EN.iter().find(|(opening, _)| {
            words
                .get(at..at + opening.len())
                .is_some_and(|found| found == *opening)
        })?;
        let next = words.get(at + opening.len())?;
        if CHATTER_EN.contains(&next.as_str()) || (asks && *bound != Bound::Listener) {
            return None;
        }
        let before = at.checked_sub(1).and_then(|before| spoken.get(before));
        match bound {
            Bound::Speaker => Some(Owner::Speaker),
            Bound::Group => Some(Owner::Group),
            Bound::Listener => {
                let called = before
                    .filter(|word| word.ends_with(','))
                    .and_then(|word| latin_name(word));
                Some(called.map_or(Owner::Listener, |name| Owner::Person { name }))
            }
            Bound::Named => before
                .and_then(|word| latin_name(word))
                .map(|name| Owner::Person { name }),
        }
    })
}

/// Says whether a sentence takes something on, in Korean or English. It goes by the form of
/// the sentence, so it can miss one and it can be wrong.
pub fn action_in(sentence: &str) -> Option<Action> {
    let owner = if sentence
        .chars()
        .any(|letter| ('가'..='힣').contains(&letter))
    {
        korean(sentence)
    } else {
        english(sentence)
    }?;
    Some(Action {
        text: sentence.trim().to_owned(),
        owner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(sentence: &str) -> Option<Owner> {
        action_in(sentence).map(|action| action.owner)
    }

    fn person(name: &str) -> Option<Owner> {
        Some(Owner::Person { name: name.into() })
    }

    #[test]
    fn korean_promises_requests_and_duties_are_found() {
        for sentence in [
            "제가 내일까지 초안 보낼게요.",
            "그건 확인해 볼게요",
            "배포는 금요일에 진행하겠습니다.",
            "민수 씨한테 자료를 전달할게요.",
        ] {
            assert_eq!(owner(sentence), Some(Owner::Speaker), "{sentence}");
        }
        assert_eq!(owner("계약서 검토해 주세요."), Some(Owner::Listener));
        assert_eq!(owner("자료 공유해 주실 수 있나요?"), Some(Owner::Listener));
        assert_eq!(
            owner("다음 주까지 테스트를 끝내야 합니다"),
            Some(Owner::Group)
        );
        assert_eq!(
            owner("김민수 대리님이 견적서를 보내기로 했습니다."),
            person("김민수 대리님")
        );
        assert_eq!(
            owner("이수진 씨, 회의실 예약 부탁드려요."),
            person("이수진 씨")
        );
        assert_eq!(
            owner("박팀장이 고객사에 연락할 예정입니다."),
            person("박팀장")
        );
        assert_eq!(owner("팀장님께서 승인해 주셔야 합니다."), person("팀장님"));
    }

    #[test]
    fn korean_small_talk_is_left_out() {
        for sentence in [
            "네, 알겠습니다.",
            "그럼 회의를 시작하겠습니다.",
            "잘 부탁드립니다.",
            "잠시만 기다려 주세요.",
            "그건 안 해도 될 것 같아요.",
            "이번에는 진행하지 않겠습니다.",
            "매출이 십 퍼센트 올랐습니다.",
            "이거 누가 해야 돼요?",
            "이 문제가 제일 큰 문제예요.",
            "다음 안건으로 넘어갈게요.",
        ] {
            assert_eq!(owner(sentence), None, "{sentence}");
        }
    }

    #[test]
    fn english_promises_requests_and_duties_are_found() {
        assert_eq!(
            owner("I'll send the draft by Friday."),
            Some(Owner::Speaker)
        );
        assert_eq!(owner("Okay, I will check the logs."), Some(Owner::Speaker));
        assert_eq!(owner("We need to fix the build."), Some(Owner::Group));
        assert_eq!(owner("Can you review the contract?"), Some(Owner::Listener));
        assert_eq!(owner("Maria, could you book the room?"), person("Maria"));
        assert_eq!(owner("So Daniel will call the customer."), person("Daniel"));
    }

    #[test]
    fn english_small_talk_is_left_out() {
        for sentence in [
            "I'll be honest, that was hard.",
            "This will take a while.",
            "It should work now.",
            "Should we wait?",
            "Will Daniel come?",
            "Can you hear me?",
            "We should not ship this.",
            "Sales went up by ten percent.",
        ] {
            assert_eq!(owner(sentence), None, "{sentence}");
        }
    }
}
