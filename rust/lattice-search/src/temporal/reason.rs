//! Answers a question from what held at one time, over several steps through the graph.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

use fancy_regex::Regex;
use lattice_graph_store::as_of::{Fact, LeftOut, Link, Snapshot, Why};
use lattice_graph_store::entity_resolution::canonical_entity_key;
use lattice_text::numeric::parse_numbers;
use serde::Serialize;

use super::calendar::DAY_SECS;
use super::parse_time_intent;
use crate::build_pattern;
use crate::query_plan::content_terms;

pub const MAX_STEPS: usize = 3;
pub const MAX_PATHS: usize = 6;
pub const MAX_FACTS: usize = 8;
const MAX_NEIGHBOURS: usize = 60;
const QUESTION_WORDS: [&str; 16] = [
    "기준",
    "당시",
    "그때",
    "시점",
    "무엇",
    "누구",
    "누가",
    "언제",
    "얼마",
    "어디",
    "알려줘",
    "뭐야",
    "as",
    "of",
    "who",
    "what",
];
const DISAGREE: [&str; 4] = ["CONTRADICTS", "CONFLICTS_WITH", "REFUTES", "DISPUTES"];
const UNITS: [&str; 22] = [
    "원",
    "달러",
    "유로",
    "엔",
    "퍼센트",
    "%",
    "명",
    "개월",
    "개",
    "일",
    "월",
    "년",
    "쪽",
    "건",
    "시간",
    "시",
    "분",
    "배",
    "대",
    "권",
    "km",
    "kg",
];

/// The question without its time, and the time it names.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub terms: Vec<String>,
    pub valid: Option<f64>,
}

/// Reads the words and the day of a question. A day without a year is the latest one before
/// `now`, because a question about a state looks back.
pub fn read_question(text: &str, now: f64) -> Question {
    static DAY: OnceLock<Regex> = OnceLock::new();
    let day = DAY.get_or_init(|| build_pattern(r"(?<![년\d])(?<!년 )(\d{1,2})월\s*(\d{1,2})일"));
    let mut text = text.trim().to_string();
    if let Ok(Some(found)) = day.captures(&text) {
        let number = |at: usize| {
            found
                .get(at)
                .and_then(|part| part.as_str().parse::<u32>().ok())
        };
        let (year, _, _) = lattice_base::pytime::civil_from_days((now / DAY_SECS).floor() as i64);
        let recent = [year, year - 1].into_iter().find(|year| {
            number(1)
                .zip(number(2))
                .and_then(|(month, day)| super::calendar::date_epoch(*year, month, day))
                .is_some_and(|start| start <= now)
        });
        if let (Some(whole), Some(year)) = (found.get(0), recent) {
            text.insert_str(whole.start(), &format!("{year}년 "));
        }
    }
    let intent = parse_time_intent(&text, now);
    let span = intent.as_of.or(intent.window);
    let valid = span.and_then(|span| {
        let until = span.until?;
        let begun = span.since.is_none_or(|since| since <= now);
        Some(if begun {
            (until - 1.0).min(now)
        } else {
            until - 1.0
        })
    });
    let terms = content_terms(&intent.search_query)
        .into_iter()
        .map(|term| term.to_lowercase())
        .filter(|term| !QUESTION_WORDS.contains(&term.as_str()))
        .collect();
    Question { terms, valid }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Path {
    pub facts: Vec<Fact>,
    /// The relationship between each fact and the next.
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    /// A relationship in the graph says that the two disagree.
    Stated,
    /// Both speak of the same subject in the same words with other numbers.
    Numbers,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Conflict {
    pub kind: ConflictKind,
    pub left: Fact,
    pub right: Fact,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reasoning {
    pub direct: Vec<Fact>,
    pub paths: Vec<Path>,
    pub conflicts: Vec<Conflict>,
    /// Knowledge that fits the question but did not hold then.
    pub left_out: Vec<LeftOut>,
    /// Knowledge that fits the question but was recorded only later.
    pub learned_later: Vec<Fact>,
}

fn matched(fact: &Fact, terms: &[String]) -> BTreeSet<usize> {
    let text = format!(
        "{} {} {}",
        fact.title,
        fact.summary,
        fact.subject.as_deref().unwrap_or("")
    )
    .to_lowercase();
    (0..terms.len())
        .filter(|at| text.contains(&terms[*at]))
        .collect()
}

/// Facts by how many words of the question they hold, best first.
fn ranked<'a>(
    facts: impl Iterator<Item = &'a Fact>,
    terms: &[String],
) -> Vec<(&'a Fact, BTreeSet<usize>)> {
    let mut found: Vec<_> = facts
        .map(|fact| (fact, matched(fact, terms)))
        .filter(|(_, hits)| !hits.is_empty())
        .collect();
    found.sort_by(|(a, left), (b, right)| {
        right
            .len()
            .cmp(&left.len())
            .then_with(|| a.node_id.cmp(&b.node_id))
    });
    let enough = found.first().map_or(0, |(_, hits)| hits.len().div_ceil(2));
    found.retain(|(_, hits)| hits.len() >= enough);
    found
}

type Neighbours<'a> = HashMap<&'a str, Vec<(&'a str, &'a Link)>>;

fn neighbours(snapshot: &Snapshot) -> Neighbours<'_> {
    let mut found: Neighbours<'_> = HashMap::new();
    for link in &snapshot.links {
        if link.from == link.to || DISAGREE.contains(&link.relation.as_str()) {
            continue;
        }
        for (near, far) in [(&link.from, &link.to), (&link.to, &link.from)] {
            let list = found.entry(near.as_str()).or_default();
            if list.len() < MAX_NEIGHBOURS {
                list.push((far.as_str(), link));
            }
        }
    }
    found
}

struct Walk<'a> {
    nodes: Vec<&'a str>,
    links: Vec<&'a Link>,
    covered: BTreeSet<usize>,
}

/// The shortest walk from `seed` to everything within reach.
fn walks_from<'a>(
    seed: &'a str,
    around: &Neighbours<'a>,
    hits: &HashMap<&str, BTreeSet<usize>>,
) -> Vec<Walk<'a>> {
    let covered = |id: &str| hits.get(id).cloned().unwrap_or_default();
    let mut seen = HashSet::from([seed]);
    let mut queue = VecDeque::from([Walk {
        nodes: vec![seed],
        links: Vec::new(),
        covered: covered(seed),
    }]);
    let mut found = Vec::new();
    while let Some(walk) = queue.pop_front() {
        let end = walk.nodes[walk.nodes.len() - 1];
        if walk.links.len() < MAX_STEPS {
            for (next, link) in around.get(end).into_iter().flatten() {
                if seen.insert(next) {
                    let mut nodes = walk.nodes.clone();
                    nodes.push(next);
                    let mut links = walk.links.clone();
                    links.push(link);
                    let covered = walk.covered.union(&covered(next)).copied().collect();
                    queue.push_back(Walk {
                        nodes,
                        links,
                        covered,
                    });
                }
            }
        }
        if !walk.links.is_empty() {
            found.push(walk);
        }
    }
    found
}

fn paths(snapshot: &Snapshot, seeds: &[&Fact], terms: &[String]) -> Vec<Path> {
    let around = neighbours(snapshot);
    let hits: HashMap<&str, BTreeSet<usize>> = snapshot
        .facts
        .values()
        .map(|fact| (fact.node_id.as_str(), matched(fact, terms)))
        .collect();
    let mut walks: Vec<Walk<'_>> = seeds
        .iter()
        .flat_map(|seed| walks_from(seed.node_id.as_str(), &around, &hits))
        .collect();
    walks.sort_by(|a, b| {
        b.covered
            .len()
            .cmp(&a.covered.len())
            .then_with(|| a.links.len().cmp(&b.links.len()))
            .then_with(|| a.nodes.cmp(&b.nodes))
    });
    let mut kept: Vec<Walk<'_>> = Vec::new();
    for walk in walks {
        let repeated = kept
            .iter()
            .any(|other| walk.nodes.iter().all(|id| other.nodes.contains(id)));
        if !repeated && kept.len() < MAX_PATHS {
            kept.push(walk);
        }
    }
    kept.into_iter()
        .map(|walk| Path {
            facts: walk
                .nodes
                .iter()
                .filter_map(|id| snapshot.facts.get(*id).cloned())
                .collect(),
            links: walk.links.into_iter().cloned().collect(),
        })
        .collect()
}

/// The numbers of a text by unit, and its other words.
fn numbers_and_words(fact: &Fact) -> (BTreeMap<&'static str, BTreeSet<String>>, BTreeSet<String>) {
    let text = format!("{} {}", fact.title, fact.summary);
    let mut numbers: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    let mut words = String::new();
    let mut from = 0;
    for mention in parse_numbers(&text) {
        words.push_str(text.get(from..mention.start).unwrap_or(""));
        words.push(' ');
        from = mention.end;
        let rest = text.get(mention.end..).unwrap_or("").trim_start();
        if let Some(unit) = UNITS.iter().find(|unit| rest.starts_with(**unit)) {
            numbers
                .entry(unit)
                .or_default()
                .insert(mention.value.to_string());
            from = text.len() - rest.len() + unit.len();
        }
    }
    words.push_str(text.get(from..).unwrap_or(""));
    let words = content_terms(&words)
        .into_iter()
        .map(|word| word.to_lowercase())
        .collect();
    (numbers, words)
}

/// Whether two facts say the same thing about one subject with other numbers.
fn numbers_disagree(a: &Fact, b: &Fact) -> bool {
    let ((left, left_words), (right, right_words)) = (numbers_and_words(a), numbers_and_words(b));
    let differs = left
        .iter()
        .any(|(unit, values)| right.get(unit).is_some_and(|other| values != other));
    let shared = left_words.intersection(&right_words).count();
    let all = left_words.union(&right_words).count();
    differs && shared * 2 >= all
}

fn conflicts(snapshot: &Snapshot, cited: &BTreeSet<&str>) -> Vec<Conflict> {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut found = Vec::new();
    let mut add = |kind: ConflictKind, a: &'_ str, b: &'_ str| {
        if let (Some(left), Some(right)) = (snapshot.facts.get(a), snapshot.facts.get(b)) {
            let pair = (left.node_id.as_str(), right.node_id.as_str());
            if !seen.contains(&(pair.1, pair.0)) && seen.insert(pair) {
                found.push(Conflict {
                    kind,
                    left: left.clone(),
                    right: right.clone(),
                });
            }
        }
    };
    for link in &snapshot.links {
        let touches = cited.contains(link.from.as_str()) || cited.contains(link.to.as_str());
        if touches && DISAGREE.contains(&link.relation.as_str()) {
            add(ConflictKind::Stated, &link.from, &link.to);
        }
    }
    let mut subjects: BTreeMap<String, Vec<&Fact>> = BTreeMap::new();
    for fact in snapshot.facts.values() {
        if let Some(subject) = &fact.subject {
            let key = canonical_entity_key(subject);
            subjects.entry(key).or_default().push(fact);
        }
    }
    for facts in subjects.values() {
        for a in facts.iter().filter(|a| cited.contains(a.node_id.as_str())) {
            for b in facts.iter().filter(|b| b.node_id != a.node_id) {
                if numbers_disagree(a, b) {
                    add(ConflictKind::Numbers, &a.node_id, &b.node_id);
                }
            }
        }
    }
    found
}

/// Finds the facts, the ways between them and the claims that disagree. Only `snapshot.facts` is
/// cited, so nothing that had ended or was replaced can support an answer.
pub fn reason(snapshot: &Snapshot, terms: &[String]) -> Reasoning {
    let direct: Vec<&Fact> = ranked(snapshot.facts.values(), terms)
        .into_iter()
        .map(|(fact, _)| fact)
        .take(MAX_FACTS)
        .collect();
    let paths = paths(snapshot, &direct, terms);
    let cited: BTreeSet<&str> = direct
        .iter()
        .copied()
        .chain(paths.iter().flat_map(|path| &path.facts))
        .map(|fact| fact.node_id.as_str())
        .collect();
    let conflicts = conflicts(snapshot, &cited);
    let others = |known: bool| {
        let fitting = snapshot
            .left_out
            .values()
            .filter(|left| (left.why == Why::NotYetKnown) != known)
            .map(|left| &left.fact);
        ranked(fitting, terms)
            .into_iter()
            .filter_map(|(fact, _)| snapshot.left_out.get(&fact.node_id).cloned())
            .take(MAX_FACTS)
            .collect::<Vec<_>>()
    };
    Reasoning {
        conflicts,
        left_out: others(true),
        learned_later: others(false).into_iter().map(|left| left.fact).collect(),
        direct: direct.into_iter().cloned().collect(),
        paths,
    }
}

#[cfg(test)]
#[path = "reason_tests.rs"]
mod tests;
