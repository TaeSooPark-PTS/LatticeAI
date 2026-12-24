//! Finds the source code that a stack trace names in the knowledge graph.

use std::collections::HashMap;

use lattice_pack_sdk::{GraphNode, Host};
use serde::Serialize;
use serde_json::Value;

/// So many files are looked up for one answer.
const MOST: usize = 40;

/// A symbol or file of the code graph.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Link {
    pub node: String,
    pub title: String,
    pub path: String,
    pub line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// How many folders of the path are the same, with the file itself.
    pub same_parts: usize,
    /// True when another file fits as well.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub uncertain: bool,
}

pub struct Links<'a> {
    host: &'a dyn Host,
    files: HashMap<String, Vec<GraphNode>>,
    available: bool,
}

fn text(properties: &Value, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| properties.get(name)?.as_str())
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn number(properties: &Value, names: &[&str]) -> Option<u32> {
    names.iter().find_map(|name| {
        let value = properties.get(name)?;
        value
            .as_u64()
            .or_else(|| value.as_str()?.parse().ok())
            .and_then(|value| u32::try_from(value).ok())
    })
}

impl<'a> Links<'a> {
    pub fn new(host: &'a dyn Host) -> Self {
        Self {
            host,
            files: HashMap::new(),
            available: true,
        }
    }

    /// False when the graph could not be asked.
    pub fn available(&self) -> bool {
        self.available
    }

    /// The smallest symbol around this line, or the file.
    pub fn find(&mut self, file: &str, line: u32, function: &str) -> Option<Link> {
        let name = file.rsplit(['/', '\\']).next()?;
        if name.is_empty() || !self.available {
            return None;
        }
        if !self.files.contains_key(name) {
            if self.files.len() >= MOST {
                return None;
            }
            let nodes = match self.host.graph_search(name, &[], 50) {
                Ok(nodes) => nodes,
                Err(_) => {
                    self.available = false;
                    return None;
                }
            };
            self.files.insert(name.to_string(), nodes);
        }
        let nodes = self.files.get(name)?;
        let last = function
            .rsplit(['.', ':', '#', '>'])
            .next()
            .unwrap_or(function);
        let mut found: Vec<(usize, bool, bool, u32, Link)> = nodes
            .iter()
            .filter_map(|node| fit(node, file, line, last))
            .collect();
        found.sort_by_key(|(parts, around, named, size, _)| {
            (std::cmp::Reverse((*parts, *around, *named)), *size)
        });
        let mut found = found.into_iter();
        let (parts, around, _, _, mut best) = found.next()?;
        best.uncertain = found.any(|(other, other_around, _, _, link)| {
            other == parts
                && other_around == around
                && (link.path != best.path || link.repo != best.repo)
        });
        Some(best)
    }
}

fn fit(
    node: &GraphNode,
    file: &str,
    line: u32,
    function: &str,
) -> Option<(usize, bool, bool, u32, Link)> {
    let properties = &node.properties;
    let path = text(properties, &["path", "file", "file_path", "filepath"])?;
    let parts = |path: &str| {
        path.split(['/', '\\'])
            .filter(|part| !part.is_empty() && *part != ".")
            .rev()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let same = parts(&path)
        .iter()
        .zip(parts(file))
        .take_while(|(one, other)| **one == *other)
        .count();
    if same == 0 {
        return None;
    }
    let start = number(properties, &["start_line", "line", "line_start"]);
    let end = number(properties, &["end_line", "line_end"]);
    let around = match (start, end) {
        (Some(start), Some(end)) if (start..=end).contains(&line) => true,
        (Some(_), Some(_)) => return None,
        _ => false,
    };
    let size = match (start, end) {
        (Some(start), Some(end)) => end - start,
        _ => u32::MAX,
    };
    let name = text(properties, &["name", "qualified_name"]).unwrap_or_else(|| node.title.clone());
    let named = !function.is_empty() && name.rsplit(['.', ':', '#']).next() == Some(function);
    Some((
        same,
        around,
        named,
        size,
        Link {
            node: node.id.clone(),
            title: node.title.clone(),
            path,
            line,
            start_line: start,
            end_line: end,
            repo: text(properties, &["repo", "repository"]),
            same_parts: same,
            uncertain: false,
        },
    ))
}
