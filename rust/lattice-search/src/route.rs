//! Decides whether a question is answered along the graph or from the texts.
//!
//! A question that names two things the graph knows asks how they stand to each other. A question
//! about a person asks for what is linked to them. Both weigh the graph more. All other questions
//! keep the weights of their class. The earlier answer to the same question is checked later, once
//! the context is known, because only the same context makes it the same answer.

use serde_json::{json, Map, Value};

use crate::policy::class_weights;

const NAMED_TYPES: [&str; 9] = [
    "Person",
    "Concept",
    "Feature",
    "Decision",
    "Meeting",
    "Organization",
    "Project",
    "Repository",
    "Workflow",
];
const MAX_NAMED: usize = 4;
const SHORTEST_NAME: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Along the relationships of the graph.
    Kag,
    /// From the texts that match.
    Rag,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kag => "kag",
            Self::Rag => "rag",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub route: Route,
    /// Titles of the graph that the question names.
    pub named: Vec<String>,
}

impl Choice {
    pub fn weights(&self, query_class: &str) -> [(&'static str, f64); 3] {
        match self.route {
            Route::Kag => class_weights("person"),
            Route::Rag => class_weights(query_class),
        }
    }

    pub fn as_json(&self) -> Value {
        json!({"path": self.route.as_str(), "named": self.named})
    }
}

/// Whether `text` holds `name` from the start of a word on. A particle may follow it.
fn names(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        let latin = name
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
        before.is_none_or(|ch| !ch.is_alphanumeric())
            && !(latin && after.is_some_and(|ch| ch.is_ascii_alphanumeric()))
    })
}

/// Chooses the path from the class of the question and from what the graph channel found.
pub fn choose(query: &str, query_class: &str, graph: &Value) -> Choice {
    let text = query.to_lowercase();
    let mut named: Vec<String> = Vec::new();
    for item in graph["matches"].as_array().into_iter().flatten() {
        let kind = item["type"].as_str().unwrap_or_default();
        let title = item["title"].as_str().unwrap_or_default().trim();
        if named.len() == MAX_NAMED {
            break;
        }
        if NAMED_TYPES.contains(&kind)
            && title.chars().count() >= SHORTEST_NAME
            && !named.iter().any(|known| known == title)
            && names(&text, &title.to_lowercase())
        {
            named.push(title.to_string());
        }
    }
    let route = match (query_class, named.len()) {
        ("code" | "recency", _) | (_, 0) => Route::Rag,
        ("person", _) | (_, 2..) => Route::Kag,
        _ => Route::Rag,
    };
    Choice { route, named }
}

pub fn asks_for_links(query: &str) -> bool {
    let lower = query.to_lowercase();
    lower.split(|ch: char| !ch.is_alphanumeric()).any(|word| {
        matches!(
            word,
            "dependencies"
                | "depends"
                | "dependency"
                | "connects"
                | "relationship"
                | "related"
                | "conflicts"
                | "contradicts"
                | "impact"
                | "affects"
                | "maintains"
                | "compare"
                | "versus"
                | "vs"
        ) || [
            "관계", "연관", "연결", "의존", "종속", "비교", "영향", "상충", "충돌", "담당",
        ]
        .iter()
        .any(|cue| word.starts_with(cue))
    })
}

pub(crate) fn weights_map(weights: [(&'static str, f64); 3]) -> Map<String, Value> {
    weights
        .into_iter()
        .map(|(channel, weight)| (channel.to_string(), Value::from(weight)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(titles: &[(&str, &str)]) -> Value {
        let matches: Vec<Value> = titles
            .iter()
            .map(|(kind, title)| json!({"type": kind, "title": title}))
            .collect();
        json!({ "matches": matches })
    }

    #[test]
    fn two_named_things_or_a_named_person_follow_the_graph() {
        let graph = found(&[
            ("Project", "한빛페이"),
            ("Concept", "Redis"),
            ("Person", "김지원"),
            ("Document", "예산"),
        ]);
        let route = |query, class| choose(query, class, &graph);
        let both = route("한빛페이가 redis를 왜 쓰나요?", "fact");
        assert_eq!(both.route, Route::Kag);
        assert_eq!(both.named, ["한빛페이", "Redis"]);
        assert_eq!(both.weights("fact"), class_weights("person"));
        assert_eq!(both.as_json()["path"], "kag");
        assert_eq!(route("한빛페이의 예산은?", "fact").route, Route::Rag);
        assert_eq!(route("김지원 님 담당은?", "person").route, Route::Kag);
        assert_eq!(route("담당자는 누구?", "person").route, Route::Rag);
        assert_eq!(route("한빛페이 redis 오류", "code").route, Route::Rag);
    }

    #[test]
    fn a_name_inside_another_word_is_not_a_name() {
        let graph = found(&[("Concept", "art"), ("Concept", "지원"), ("Concept", "a")]);
        assert!(choose("start the party", "fact", &graph).named.is_empty());
        assert!(choose("정부지원 사업 a", "fact", &graph).named.is_empty());
        assert_eq!(
            choose("art와 지원은", "fact", &graph).named,
            ["art", "지원"]
        );
    }
}
