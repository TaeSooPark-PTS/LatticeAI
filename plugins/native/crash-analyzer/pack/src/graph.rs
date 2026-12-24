//! Finds the code of a frame in the code graph.

use std::collections::BTreeMap;

use lattice_pack_sdk::{GraphNode, Host, PackResult};
use serde_json::{json, Value};

use crate::model::base_name;

const KIND: &str = "code_symbol";
const MOST_LOOKUPS: usize = 200;

fn number(node: &GraphNode, name: &str) -> Option<u64> {
    node.properties.get(name).and_then(Value::as_u64)
}

fn text<'n>(node: &'n GraphNode, name: &str) -> Option<&'n str> {
    node.properties.get(name).and_then(Value::as_str)
}

/// How many folders at the end of two paths are the same, or nothing when the file names differ.
fn shared_folders(left: &str, right: &str) -> Option<usize> {
    let parts = |path: &str| -> Vec<String> {
        path.replace('\\', "/")
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_owned)
            .collect()
    };
    let same = parts(left)
        .iter()
        .rev()
        .zip(parts(right).iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    same.checked_sub(1)
}

/// The last part of a name, without types and arguments.
fn short_name(function: &str) -> &str {
    let plain = function.split(['<', '(']).next().unwrap_or(function);
    let plain = if plain.is_empty() { function } else { plain };
    plain.rsplit(['.', ':', '#']).next().unwrap_or(plain)
}

fn has_name(node: &GraphNode, function: &str) -> bool {
    let whole = text(node, "qualified_name").unwrap_or(&node.title);
    whole == function || short_name(whole) == short_name(function)
}

pub struct CodeGraph<'h> {
    host: &'h dyn Host,
    seen: BTreeMap<String, Vec<GraphNode>>,
}

impl<'h> CodeGraph<'h> {
    pub fn new(host: &'h dyn Host) -> Self {
        Self {
            host,
            seen: BTreeMap::new(),
        }
    }

    fn search(&mut self, query: &str) -> PackResult<Vec<GraphNode>> {
        if let Some(found) = self.seen.get(query) {
            return Ok(found.clone());
        }
        if query.is_empty() || self.seen.len() >= MOST_LOOKUPS {
            return Ok(Vec::new());
        }
        let found = self.host.graph_search(query, &[KIND.to_owned()], 100)?;
        self.seen.insert(query.to_owned(), found.clone());
        Ok(found)
    }

    /// The smallest piece of code around the line, or the one with the name of the function.
    pub fn find(
        &mut self,
        function: Option<&str>,
        file: Option<&str>,
        line: Option<u32>,
    ) -> PackResult<Value> {
        let mut nodes = Vec::new();
        if let Some(function) = function {
            nodes.extend(self.search(short_name(function))?);
        }
        if let Some(file) = file {
            nodes.extend(self.search(base_name(file))?);
        }
        if let (Some(file), Some(line)) = (file, line.map(u64::from)) {
            let best = nodes
                .iter()
                .filter_map(|node| {
                    let folders = shared_folders(file, text(node, "path")?)?;
                    let (start, end) = (number(node, "start_line")?, number(node, "end_line")?);
                    (start <= line && line <= end)
                        .then_some(((usize::MAX - folders, end - start), node))
                })
                .min_by_key(|(order, _)| *order);
            if let Some((_, node)) = best {
                let same = function.is_none_or(|function| has_name(node, function));
                return Ok(entry(node, if same { "line_and_name" } else { "line" }));
            }
        }
        let mut named = nodes.iter().filter(|node| {
            function.is_some_and(|function| has_name(node, function))
                && file.is_none_or(|file| {
                    text(node, "path").is_some_and(|path| shared_folders(file, path).is_some())
                })
        });
        let first = named.next();
        // WHY: two places with the same name would be a guess.
        Ok(
            match (
                first,
                named.find(|node| Some(&node.id) != first.map(|first| &first.id)),
            ) {
                (Some(node), None) => entry(node, "name"),
                _ => Value::Null,
            },
        )
    }
}

fn entry(node: &GraphNode, by: &str) -> Value {
    json!({
        "id": node.id,
        "name": text(node, "qualified_name").unwrap_or(&node.title),
        "path": text(node, "path").unwrap_or_default(),
        "by": by,
    })
}

#[cfg(test)]
mod tests {
    use super::{shared_folders, short_name};

    #[test]
    fn paths_are_compared_from_their_end() {
        assert_eq!(shared_folders("/build/shop/src/a.rs", "src/a.rs"), Some(1));
        assert_eq!(shared_folders("C:\\w\\src\\a.rs", "src/a.rs"), Some(1));
        assert_eq!(shared_folders("lib/a.rs", "src/a.rs"), Some(0));
        assert_eq!(shared_folders("src/b.rs", "src/a.rs"), None);
    }

    #[test]
    fn names_are_compared_by_their_last_part() {
        assert_eq!(short_name("shop::Order::total"), "total");
        assert_eq!(short_name("shop::parse<u8>"), "parse");
        assert_eq!(short_name("main.주문"), "주문");
    }
}
