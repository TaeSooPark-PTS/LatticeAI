use std::collections::BTreeSet;

use lattice_core::tokens::{estimate_tokens, TokenPrefix};
use lattice_harness_api::ids::ChunkId;
use lattice_harness_api::retrieval::RetrievedChunk;
use lattice_ingest::chunk::ast::{ast_segments, CodeLanguage};
use serde_json::{Map, Value};

use crate::rrf::FusedHit;

const SOURCE_KEYS: [&str; 5] = ["source_path", "path", "file_path", "url", "source"];
const SECTION_KEYS: [&str; 4] = ["heading_path", "section_path", "symbol_path", "section"];
const CODE_SPLIT_TOKENS: usize = 400;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Candidate {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub section: String,
    pub text: String,
    pub source: String,
    pub node_type: String,
    pub metadata: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParentText {
    pub id: String,
    pub title: String,
    pub text: String,
    pub source: String,
}

pub fn metadata_string(metadata: &Map<String, Value>, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|key| metadata.get(*key))
        .find_map(|value| match value {
            Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

pub fn source_of(id: &str, metadata: &Map<String, Value>) -> String {
    let found = metadata_string(metadata, &SOURCE_KEYS);
    if found.is_empty() {
        format!("node:{id}")
    } else {
        found
    }
}

pub fn section_of(metadata: &Map<String, Value>) -> String {
    let found = metadata_string(metadata, &SECTION_KEYS);
    if found.is_empty() {
        lattice_core::pytext::citation_locator(metadata)
    } else {
        found
    }
}

pub fn context_header(title: &str, section: &str) -> String {
    let title = title.trim();
    let section = section.trim();
    match (title.is_empty(), section.is_empty()) {
        (false, false) => format!("{title} > {section}"),
        (false, true) => title.to_string(),
        (true, false) => section.to_string(),
        (true, true) => String::new(),
    }
}

pub fn chunk_tokens(header: &str, text: &str) -> u32 {
    let tokens = if header.is_empty() {
        estimate_tokens(text)
    } else {
        estimate_tokens(&format!("{header}\n{text}"))
    };
    u32::try_from(tokens).unwrap_or(u32::MAX)
}

pub fn build_chunk(hit: &FusedHit, candidate: &Candidate) -> RetrievedChunk {
    let header = context_header(&candidate.title, &candidate.section);
    let tokens = chunk_tokens(&header, &candidate.text);
    RetrievedChunk {
        chunk_id: hit.chunk_id.clone(),
        parent_id: candidate.parent_id.clone().map(ChunkId::new),
        source: candidate.source.clone(),
        context_header: header,
        text: candidate.text.clone(),
        fused_score: hit.fused_score,
        channel_scores: hit.channel_scores.clone(),
        tokens,
    }
}

pub fn expand_parents<F>(chunks: Vec<RetrievedChunk>, mut parent: F) -> Vec<RetrievedChunk>
where
    F: FnMut(&str) -> Option<ParentText>,
{
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::with_capacity(chunks.len());
    for mut chunk in chunks {
        let key = chunk
            .parent_id
            .as_ref()
            .map(|id| id.as_str().to_string())
            .unwrap_or_else(|| chunk.chunk_id.as_str().to_string());
        if !seen.insert(key) {
            continue;
        }
        if let Some(parent_id) = chunk.parent_id.clone() {
            if let Some(found) = parent(parent_id.as_str()) {
                chunk.text = found.text;
                chunk.source = found.source;
                chunk.context_header = context_header(&found.title, "");
                chunk.tokens = chunk_tokens(&chunk.context_header, &chunk.text);
            }
        }
        out.push(chunk);
    }
    out
}

pub fn apply_token_budget(chunks: Vec<RetrievedChunk>, token_budget: u32) -> Vec<RetrievedChunk> {
    if token_budget == 0 {
        return chunks;
    }
    let mut used = 0u64;
    let mut out = Vec::new();
    for chunk in chunks {
        let next = used + u64::from(chunk.tokens);
        if next > u64::from(token_budget) {
            break;
        }
        used = next;
        out.push(chunk);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSegment {
    pub start_line: u32,
    pub end_line: u32,
    pub symbol_path: String,
    pub text: String,
}

pub fn code_segments(filename: &str, text: &str) -> Option<Vec<CodeSegment>> {
    let language = CodeLanguage::from_filename(filename)?;
    let chars: Vec<char> = text.chars().collect();
    let prefix = TokenPrefix::new(&chars);
    let segments = ast_segments(&chars, &prefix, language, CODE_SPLIT_TOKENS)?;
    let mut line_of = Vec::with_capacity(chars.len() + 1);
    let mut line = 1u32;
    for c in &chars {
        line_of.push(line);
        if *c == '\n' {
            line += 1;
        }
    }
    line_of.push(line);
    Some(
        segments
            .into_iter()
            .filter(|segment| segment.end > segment.start)
            .map(|segment| {
                let body: String = chars[segment.start..segment.end].iter().collect();
                let leading = body.len() - body.trim_start().len();
                let start_char = segment.start + body[..leading].chars().count();
                CodeSegment {
                    start_line: line_of[start_char.min(chars.len())],
                    end_line: line_of[segment.end.saturating_sub(1).min(chars.len())],
                    symbol_path: segment.symbol_path.unwrap_or_default(),
                    text: body.trim().to_string(),
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::retrieval::{ChannelScore, RetrievalChannel};

    fn chunk(id: &str, parent: Option<&str>, text: &str, tokens: u32) -> RetrievedChunk {
        RetrievedChunk {
            chunk_id: ChunkId::new(id),
            parent_id: parent.map(ChunkId::new),
            source: format!("node:{id}"),
            context_header: String::new(),
            text: text.to_string(),
            fused_score: 0.01,
            channel_scores: vec![ChannelScore {
                channel: RetrievalChannel::Bm25,
                rank: 1,
                score: 1.0,
            }],
            tokens,
        }
    }

    #[test]
    fn context_header_joins_title_and_section_and_counts_in_tokens() {
        assert_eq!(
            context_header("Guide", "Install > Linux"),
            "Guide > Install > Linux"
        );
        assert_eq!(context_header("", "Install"), "Install");
        assert_eq!(context_header("  ", " "), "");
        let bare = chunk_tokens("", "alpha beta");
        let headed = chunk_tokens("Guide", "alpha beta");
        assert!(headed > bare);
    }

    #[test]
    fn parent_text_replaces_children_once_per_parent() {
        let chunks = vec![
            chunk("c1", Some("p"), "child one", 2),
            chunk("c2", Some("p"), "child two", 2),
            chunk("solo", None, "solo text", 2),
            chunk("p", None, "parent itself", 2),
        ];
        let expanded = expand_parents(chunks, |id| {
            (id == "p").then(|| ParentText {
                id: "p".into(),
                title: "Parent Doc".into(),
                text: "the whole parent body".into(),
                source: "docs/parent.md".into(),
            })
        });
        let ids: Vec<&str> = expanded.iter().map(|c| c.chunk_id.as_str()).collect();
        assert_eq!(ids, vec!["c1", "solo"]);
        assert_eq!(expanded[0].text, "the whole parent body");
        assert_eq!(
            expanded[0].parent_id.as_ref().map(ChunkId::as_str),
            Some("p")
        );
        assert_eq!(expanded[0].context_header, "Parent Doc");
        assert_eq!(
            expanded[0].tokens,
            chunk_tokens("Parent Doc", "the whole parent body")
        );
    }

    #[test]
    fn budget_truncates_the_list_and_never_a_body() {
        let chunks = vec![
            chunk("a", None, "aaaa", 5),
            chunk("b", None, "bbbb", 5),
            chunk("c", None, "c", 1),
        ];
        let kept = apply_token_budget(chunks.clone(), 9);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].text, "aaaa");
        assert_eq!(apply_token_budget(chunks.clone(), 0).len(), 3);
        assert!(apply_token_budget(chunks, 4).is_empty());
    }

    #[test]
    fn code_segments_follow_the_ast_with_line_numbers() {
        let source = "fn alpha() -> u32 {\n    1\n}\n\nfn beta() {\n    alpha();\n}\n";
        let segments = code_segments("src/lib.rs", source).expect("rust parses");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].symbol_path, "fn alpha");
        assert_eq!(segments[0].start_line, 1);
        assert_eq!(segments[1].symbol_path, "fn beta");
        assert_eq!(segments[1].start_line, 5);
        assert!(segments[1].text.starts_with("fn beta()"));
        assert!(code_segments("notes.txt", "plain").is_none());
    }

    #[test]
    fn source_and_section_come_from_metadata() {
        let mut meta = Map::new();
        assert_eq!(source_of("n1", &meta), "node:n1");
        meta.insert("path".into(), Value::from("docs/a.md"));
        meta.insert("heading_path".into(), Value::from("Intro > Setup"));
        assert_eq!(source_of("n1", &meta), "docs/a.md");
        assert_eq!(section_of(&meta), "Intro > Setup");
    }
}
