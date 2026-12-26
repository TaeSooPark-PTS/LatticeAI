use std::collections::HashSet;
use std::sync::LazyLock;

use fancy_regex::Regex;
use serde_json::{json, Map, Value};

use super::build;
use lattice_store_api::extraction::{SemanticSpec, TripleSpec};

static SENTENCE_SPLIT: LazyLock<Regex> = LazyLock::new(|| build(r#"(?<=[.!?\n])\s+|\n{2,}"#));
static RE_DECISION: LazyLock<Regex> =
    LazyLock::new(|| build(r#"(결정|확정|하기로|decided|decision)"#));
static RE_TASK: LazyLock<Regex> =
    LazyLock::new(|| build(r#"(todo|해야|하자|진행|구현|수정|확인|next|task|\[ \])"#));
static EN_DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
    build(
        r#"(?i)^\s*(?:is|are|was|were)\s+(?:a|an|the)?\s*$|^\s*(?:refers?\s+to|means?|stands\s+for|is\s+defined\s+as|is\s+known\s+as|is\s+short\s+for)\s*$"#,
    )
});
static KO_DEFINITION_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    build(
        r#"(?:이다|입니다|이란다|이에요|예요|을 뜻한다|를 뜻한다|을 의미한다|를 의미한다|을 말한다|를 말한다|이라고 한다|라고 한다|이라 한다)\s*[.!?]?\s*$"#,
    )
});
static KO_DEFINITION_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    build(r#"(?<=[가-힣])(?:이란|란|라는 것은|라 함은)\s|(?:의 정의는|정의는)\s"#)
});
static EN_PART_FORWARD: LazyLock<Regex> = LazyLock::new(|| {
    build(
        r#"(?i)^\s*(?:is|are|was|were)?\s*(?:a|an|the)?\s*(?:part\s+of|component\s+of|subset\s+of|member\s+of|belongs?\s+to|lives?\s+(?:in|under)|sits?\s+(?:in|under))\s*$"#,
    )
});
static EN_PART_REVERSE: LazyLock<Regex> = LazyLock::new(|| {
    build(r#"(?i)^\s*(?:consists?\s+of|comprises?|is\s+made\s+(?:up\s+)?of)\s*$"#)
});
static KO_PART_FORWARD: LazyLock<Regex> =
    LazyLock::new(|| build(r#"(?:의 일부|의 구성요소|의 하위|에 속한|에 포함된|의 부분)"#));
static KO_PART_REVERSE: LazyLock<Regex> =
    LazyLock::new(|| build(r#"(?:로 구성|으로 구성|의 하위 항목)"#));
static EN_CONTRAST: LazyLock<Regex> = LazyLock::new(|| {
    build(
        r#"(?i)(?:\bunlike\b|\binstead\s+of\b|\brather\s+than\b|\bcontrary\s+to\b|\bas\s+opposed\s+to\b|\bnot\b[^.]{0,20}\bbut\b)"#,
    )
});
static KO_CONTRAST: LazyLock<Regex> =
    LazyLock::new(|| build(r#"(?:아니라|아닌|대신|와 달리|과 달리|반면|이 아니고|가 아니고)"#));
static HEADING: LazyLock<Regex> = LazyLock::new(|| build(r#"(?m)^(#{1,6}) (.*)$"#));

static VERBS: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
        ("언급함", r"언급|mention|refer|cited"),
        ("포함함", r"포함|include|consist|구성|탑재|contains"),
        ("해결함", r"해결|resolv|fix|수정|고쳤|closed"),
        ("의존함", r"의존|depend|require|필요|based on"),
        ("설명함", r"설명|explain|describe|정의|란|이란|means"),
        ("비교함", r"비교|versus|vs\.?|차이|다르|compare"),
        ("사용함", r"사용|use|활용|이용|apply|쓴다|쓰는|씁니다|썼다"),
        ("연결함", r"연결|connect|통합|integrate|연동|link"),
        ("확장함", r"확장|extend|플러그인|plugin|addon"),
        ("생성함", r"생성|만들|create|generate|build|produced"),
        ("대체함", r"대체|replace|instead|alternative"),
        ("지원함", r"지원|support|제공|provide|offer"),
        ("발생함", r"발생|occur|throw|raise|triggered"),
        ("관련됨", r"관련|related|associated|연관"),
    ]
    .into_iter()
    .map(|(label, pattern)| (label, build(pattern)))
    .collect()
});

fn matches(pattern: &Regex, text: &str) -> bool {
    pattern.is_match(text).unwrap_or(false)
}

fn verb(text: &str) -> Option<&'static str> {
    let lowered = text.to_lowercase();
    VERBS
        .iter()
        .find_map(|(label, regex)| matches(regex, &lowered).then_some(*label))
}

fn headings(text: &str) -> Vec<(usize, String)> {
    let mut stack = Vec::new();
    HEADING
        .captures_iter(text)
        .filter_map(Result::ok)
        .map(|caps| {
            let level = caps[1].len();
            while stack.last().is_some_and(|&(previous, _)| previous >= level) {
                stack.pop();
            }
            stack.push((level, caps.get(2).unwrap().as_str().trim()));
            (
                caps.get(0).unwrap().start(),
                stack
                    .iter()
                    .map(|&(_, title)| title)
                    .collect::<Vec<_>>()
                    .join(" > "),
            )
        })
        .collect()
}

fn heading_at(headings: &[(usize, String)], offset: usize) -> &str {
    let index = headings.partition_point(|&(start, _)| start <= offset);
    headings[..index].last().map_or("", |(_, path)| path)
}

fn positions<'a>(sentence: &str, concepts: &'a [String]) -> Vec<(usize, &'a str)> {
    let lower = sentence.to_lowercase();
    let mut found: Vec<_> = concepts
        .iter()
        .filter_map(|concept| {
            let at = lower.find(&concept.to_lowercase())?;
            let offset = if lower.len() == sentence.len() && sentence.is_char_boundary(at) {
                at
            } else {
                let index = lower[..at].chars().count();
                sentence
                    .char_indices()
                    .nth(index)
                    .map_or(sentence.len(), |(at, _)| at)
            };
            Some((offset, concept.as_str()))
        })
        .collect();
    found.sort_unstable();
    found
        .iter()
        .copied()
        .filter(|&(start, term)| {
            !found.iter().any(|&(other_at, other)| {
                term != other
                    && other_at <= start
                    && sentence[other_at..start].chars().count() + term.chars().count()
                        <= other.chars().count()
            })
        })
        .collect()
}

fn end_of(sentence: &str, at: usize, term: &str) -> usize {
    let end = at + term.len();
    if sentence.is_char_boundary(end) && sentence[at..end].to_lowercase() == term.to_lowercase() {
        end
    } else {
        sentence[at..]
            .char_indices()
            .nth(term.chars().count())
            .map_or(sentence.len(), |(end, _)| at + end)
    }
}

type Relation<'a> = (&'a str, &'a str, &'static str, &'static str, f64);

fn typed_relation<'a>(
    sentence: &str,
    (left_at, left): (usize, &'a str),
    (right_at, right): (usize, &'a str),
    adjacent: bool,
) -> Option<Relation<'a>> {
    let left_end = end_of(sentence, left_at, left);
    let right_end = end_of(sentence, right_at, right);
    let after = &sentence[right_end..];
    if adjacent {
        let between = sentence.get(left_end..right_at).unwrap_or("");
        if matches(&EN_DEFINITION, between)
            || (matches(&KO_DEFINITION_TAIL, sentence) && matches(&KO_DEFINITION_HEAD, sentence))
        {
            return Some((left, right, "설명함", "definition", 1.0));
        }
        if matches(&EN_PART_FORWARD, between)
            || KO_PART_FORWARD
                .find(after)
                .ok()
                .flatten()
                .is_some_and(|m| m.start() == 0)
        {
            return Some((left, right, "구성요소", "structure", 0.9));
        }
        if matches(&EN_PART_REVERSE, between)
            || KO_PART_REVERSE
                .find(after)
                .ok()
                .flatten()
                .is_some_and(|m| m.start() == 0)
        {
            return Some((right, left, "구성요소", "structure", 0.9));
        }
        if matches(&EN_CONTRAST, between) || matches(&KO_CONTRAST, between) {
            return Some((left, right, "상충함", "contrast", 0.9));
        }
        if let Some(label) = verb(between) {
            return Some((left, right, label, "verb", 1.0));
        }
    }
    let subject = ["은", "는", "이", "가", "께서"]
        .iter()
        .any(|mark| sentence[left_end..].starts_with(mark));
    let object = after.starts_with(['을', '를']);
    if subject && object {
        return verb(after).map(|label| (left, right, label, "verb", 1.0));
    }
    None
}

pub(super) fn extract_triples(text: &str, concepts: &[String], limit: usize) -> Vec<TripleSpec> {
    let mut triples = Vec::new();
    if concepts.len() < 2 || limit == 0 {
        return triples;
    }
    let headings = headings(text);
    let mut seen = HashSet::new();
    let mut cursor = 0;
    for (end, next) in SENTENCE_SPLIT
        .find_iter(text)
        .filter_map(Result::ok)
        .map(|m| (m.start(), m.end()))
        .chain(std::iter::once((text.len(), text.len())))
    {
        let raw = &text[cursor..end];
        let sentence = raw.trim();
        let section = heading_at(&headings, cursor + raw.len() - raw.trim_start().len()).trim();
        cursor = next;
        if sentence.chars().take(8).count() < 8 {
            continue;
        }
        let present = positions(sentence, concepts);
        if present.len() < 2 {
            continue;
        }
        let mut emit = |(left, right, label, evidence, weight): Relation<'_>| {
            let mut pair = [left.to_lowercase(), right.to_lowercase()];
            pair.sort_unstable();
            if seen.insert((pair, label)) {
                let context = if section.is_empty() {
                    sentence.chars().take(240).collect()
                } else {
                    format!("[{section}] {sentence}")
                        .chars()
                        .take(240)
                        .collect()
                };
                triples.push(TripleSpec {
                    subject: left.into(),
                    object: right.into(),
                    relation: label.into(),
                    weight,
                    context,
                    evidence: evidence.into(),
                    confidence: None,
                });
            }
            triples.len() == limit
        };
        let adjacent = present.windows(2).map(|pair| (pair[0], pair[1], true));
        let distant = present.iter().enumerate().flat_map(|(i, &left)| {
            present
                .iter()
                .skip(i + 2)
                .map(move |&right| (left, right, false))
        });
        let mut pending = Vec::new();
        let mut claimed = HashSet::new();
        for (left, right, adjacent) in adjacent.chain(distant) {
            if let Some(relation) = typed_relation(sentence, left, right, adjacent) {
                claimed.extend([left.1, right.1]);
                if emit(relation) {
                    return triples;
                }
            } else if adjacent {
                pending.push((left.1, right.1));
            }
        }
        let coarse = verb(sentence);
        if coarse.is_some() || present.len() <= 4 {
            let (label, evidence, weight) = coarse
                .map_or(("관련됨", "cooccurrence", 0.35), |label| {
                    (label, "verb", 1.0)
                });
            for (left, right) in pending {
                if !claimed.contains(left)
                    && !claimed.contains(right)
                    && emit((left, right, label, evidence, weight))
                {
                    return triples;
                }
            }
        }
    }
    triples
}

pub(super) fn semantic_items(text: &str) -> Vec<SemanticSpec> {
    let headings = headings(text);
    let mut items = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let section = heading_at(&headings, offset);
        offset += raw.len();
        let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.chars().take(6).count() < 6 {
            continue;
        }
        let lower = line.to_lowercase();
        for (kind, pattern) in [("Decision", &*RE_DECISION), ("Task", &*RE_TASK)] {
            if matches(pattern, &lower) {
                let title: String = line.chars().take(120).collect();
                let summary: String = line.chars().take(500).collect();
                let mut raw = Map::from_iter([
                    ("type".into(), json!(kind)),
                    ("title".into(), json!(title)),
                    ("summary".into(), json!(summary)),
                ]);
                if !section.is_empty() {
                    raw.insert("section".into(), Value::from(section));
                }
                items.push(SemanticSpec {
                    item_type: kind.into(),
                    title,
                    summary,
                    raw,
                });
                if items.len() == 8 {
                    return items;
                }
            }
        }
    }
    items
}
