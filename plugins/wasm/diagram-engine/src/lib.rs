use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, PartialEq)]
pub struct Graph(BTreeSet<(String, String)>);
fn id(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')).then(|| s.to_owned())
}
impl Graph {
    pub fn mermaid(input: &str) -> Option<Self> {
        let mut edges = BTreeSet::new();
        for l in input.lines() {
            if l == "flowchart LR" || l.is_empty() {
                continue;
            }
            let (a, b) = l.split_once("-->")?;
            edges.insert((id(a)?, id(b)?));
        }
        Some(Self(edges))
    }
    pub fn text(&self) -> String {
        let mut s = "flowchart LR\n".to_owned();
        for (a, b) in &self.0 {
            s.push_str(&format!("{a} --> {b}\n"))
        }
        s
    }
    pub fn layout(&self) -> BTreeMap<&str, (usize, usize)> {
        self.0
            .iter()
            .flat_map(|(a, b)| [a.as_str(), b.as_str()])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, (20 + i % 4 * 180, 30 + i / 4 * 90)))
            .collect()
    }
    pub fn drawing(&self) -> (Value, String) {
        let positions = self.layout();
        let mut elements = vec![];
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="740" height="{}">"#,
            100 + positions.len() / 4 * 90
        );
        for (i, (a, b)) in self.0.iter().enumerate() {
            let (x, y) = positions[a.as_str()];
            let (u, v) = positions[b.as_str()];
            elements.push(json!({"type":"arrow","id":format!("edge-{i}"),"x":x,"y":y,"points":[[0,0],[u as i64-x as i64,v as i64-y as i64]],"startBinding":{"elementId":a},"endBinding":{"elementId":b}}));
            svg.push_str(&format!(
                r#"<line x1="{x}" y1="{y}" x2="{u}" y2="{v}" stroke="gray"/>"#
            ));
        }
        for (name, (x, y)) in positions {
            elements.push(json!({"id":name,"type":"text","x":x,"y":y,"text":name}));
            svg.push_str(&format!(r#"<text x="{x}" y="{y}">{name}</text>"#))
        }
        svg.push_str("</svg>");
        (
            json!({"type":"excalidraw","version":2,"elements":elements}),
            svg,
        )
    }
    pub fn from_drawing(v: &Value) -> Option<Self> {
        let mut e = BTreeSet::new();
        for a in v["elements"].as_array()? {
            if a["type"] == "arrow" {
                e.insert((
                    id(a["startBinding"]["elementId"].as_str()?)?,
                    id(a["endBinding"]["elementId"].as_str()?)?,
                ));
            }
        }
        Some(Self(e))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let g = Graph::mermaid("B --> C\nA --> B").unwrap();
        assert_eq!(Graph::from_drawing(&g.drawing().0).unwrap(), g);
        assert!(Graph::mermaid("<script> --> A").is_none());
        assert_eq!(Graph::mermaid(&g.text()).unwrap(), g);
    }
}
