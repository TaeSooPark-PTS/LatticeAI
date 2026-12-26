//! Lets the chat of an administrator use what this device noticed, once that is turned on.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_auth::policy::role_has_capability;
use lattice_auth::AuthState;
use lattice_backends::runtime::ModelRuntime;
use lattice_base::store::perception::{Perception, Source};
use lattice_chat::{NoticedText, NoticedTexts};

use super::{filter, Observation};

const MOST_LOOKED_AT: usize = 1_000;
const MOST_TOLD: usize = 12;
/// How many of the newest texts are told when the question names their source.
const MOST_NEWEST: usize = 5;

/// Words with which a person means one source as a whole.
const NAMES: [(Source, &[&str]); 4] = [
    (
        Source::Clipboard,
        &[
            "clipboard",
            "i copied",
            "just copied",
            "클립보드",
            "복사한",
            "복사했",
        ],
    ),
    (
        Source::Terminal,
        &[
            "in the terminal",
            "command i ran",
            "commands i ran",
            "터미널",
            "실행한 명령",
        ],
    ),
    (
        Source::Browser,
        &[
            "open tab",
            "page i read",
            "page i opened",
            "web page i",
            "열린 탭",
            "보던 페이지",
            "보던 글",
            "본 웹",
        ],
    ),
    (
        Source::Screen,
        &["on my screen", "화면에서 본", "화면에 있던"],
    ),
];

/// The noticed texts for the chat.
pub struct ChatEyes {
    pub auth: Arc<AuthState>,
    pub observation: Arc<Observation>,
    pub models: Arc<ModelRuntime>,
}

fn is_wide(c: char) -> bool {
    ('\u{ac00}'..='\u{d7a3}').contains(&c)
        || ('\u{3040}'..='\u{30ff}').contains(&c)
        || ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// Words that say something. Korean, Japanese and Chinese words count by pairs of letters, because
/// their endings change.
fn marks(text: &str) -> BTreeSet<String> {
    const COMMON: [&str; 20] = [
        "the", "and", "what", "when", "where", "which", "how", "was", "were", "for", "with",
        "that", "this", "from", "did", "does", "you", "are", "about", "tell",
    ];
    const COMMON_WIDE: [&str; 12] = [
        "어디", "언제", "무엇", "뭐야", "알려", "려줘", "해줘", "있어", "어요", "나요", "습니",
        "니다",
    ];
    let mut marks = BTreeSet::new();
    let lower = text.to_lowercase();
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        let letters: Vec<char> = word.chars().collect();
        if letters.iter().copied().any(is_wide) {
            marks.extend(
                letters
                    .windows(2)
                    .map(|pair| pair.iter().collect::<String>())
                    .filter(|pair| !COMMON_WIDE.contains(&pair.as_str())),
            );
        } else if letters.len() >= 3 && !COMMON.contains(&word) {
            marks.insert(word.to_owned());
        }
    }
    marks
}

/// The texts that fit the question, the best first and the newest first among equals.
fn fitting(question: &str, found: Vec<Perception>) -> Vec<Perception> {
    let lower = question.to_lowercase();
    let named: Vec<Source> = NAMES
        .iter()
        .filter(|(_, names)| names.iter().any(|name| lower.contains(name)))
        .map(|(source, _)| *source)
        .collect();
    let wanted = marks(question);
    let enough = wanted.len().div_ceil(3).clamp(1, 4);
    let mut newest = [0_usize; Source::ALL.len()];
    let mut scored: Vec<(usize, Perception)> = found
        .into_iter()
        .filter_map(|item| {
            let shared = marks(&item.text).intersection(&wanted).count();
            let place = Source::ALL
                .iter()
                .position(|source| *source == item.source)?;
            let is_newest = named.contains(&item.source) && newest[place] < MOST_NEWEST;
            newest[place] += 1;
            let score = shared + if is_newest { wanted.len() + 1 } else { 0 };
            (is_newest || shared >= enough).then_some((score, item))
        })
        .collect();
    scored
        .sort_by_key(|(score, item)| (std::cmp::Reverse(*score), std::cmp::Reverse(item.last_ms)));
    scored
        .into_iter()
        .take(MOST_TOLD)
        .map(|(_, item)| item)
        .collect()
}

/// The lines that do not talk to an assistant. Nothing, when the rest still does as a whole.
fn without_orders(text: &str) -> Option<String> {
    let rest: Vec<&str> = text
        .lines()
        .filter(|line| !filter::addresses_an_assistant(line))
        .collect();
    let rest = rest.join("\n");
    (!rest.trim().is_empty() && !filter::addresses_an_assistant(&rest)).then_some(rest)
}

fn minutes_since(then_ms: i64) -> u32 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let now = i64::try_from(now).unwrap_or(i64::MAX);
    u32::try_from((now - then_ms).max(0) / 60_000).unwrap_or(u32::MAX)
}

impl ChatEyes {
    /// Noticed texts belong to the administrators of this device, like every route to them.
    fn may_read(&self, reader: Option<&str>) -> bool {
        self.auth.trusted_local_owner()
            || reader.is_some_and(|email| {
                let users = self.auth.users().load();
                role_has_capability(&self.auth.get_user_role(email, &users), "admin:users")
            })
    }
}

impl NoticedTexts for ChatEyes {
    fn is_on_this_device(&self, model: &str) -> bool {
        self.models.is_on_this_device(model)
    }

    fn about(&self, reader: Option<&str>, question: &str) -> Vec<NoticedText> {
        if !self.observation.settings().chat || !self.may_read(reader) {
            return Vec::new();
        }
        let found = match self.observation.find(None, "", MOST_LOOKED_AT) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!("noticed texts could not be read for the chat: {error}");
                return Vec::new();
            }
        };
        fitting(question, found)
            .into_iter()
            .filter_map(|item| {
                Some(NoticedText {
                    source: item.source.as_str(),
                    text: without_orders(&item.text)?,
                    app: item.app,
                    minutes_ago: minutes_since(item.last_ms),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_base::store::perception::Kind;

    fn item(id: i64, source: Source, text: &str) -> Perception {
        Perception {
            id,
            source,
            kind: Kind::Text,
            app: "app".into(),
            text: text.into(),
            times: 1,
            first_ms: id,
            last_ms: id,
            expires_ms: i64::MAX,
        }
    }

    fn told(question: &str) -> Vec<i64> {
        let found = vec![
            item(
                4,
                Source::Clipboard,
                "부산행 기차는 오전 9시 12분에 출발합니다",
            ),
            item(3, Source::Browser, "The quarterly budget is 40 million"),
            item(2, Source::Terminal, "cargo test --workspace"),
            item(1, Source::Browser, "오늘 점심 메뉴는 비빔밥"),
        ];
        fitting(question, found)
            .iter()
            .map(|item| item.id)
            .collect()
    }

    #[test]
    fn only_texts_that_share_words_with_the_question_are_told() {
        assert_eq!(told("부산 가는 기차 언제 출발해?"), [4]);
        assert_eq!(told("How big is the quarterly budget?"), [3]);
        assert!(told("안녕, 잘 지내?").is_empty());
        assert!(told("Write a poem about winter").is_empty());
    }

    #[test]
    fn a_question_can_name_a_source() {
        assert_eq!(told("방금 복사한 거 요약해줘"), [4]);
        assert_eq!(told("what did I run in the terminal"), [2]);
    }
}
