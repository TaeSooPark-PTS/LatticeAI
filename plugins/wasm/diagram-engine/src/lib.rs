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
        let mut nodes = self
            .0
            .iter()
            .flat_map(|(a, b)| [a.as_str(), b.as_str()])
            .collect::<BTreeSet<_>>();
        let mut positions = BTreeMap::new();
        let mut indegree = BTreeMap::new();
        let mut neighbors = BTreeMap::new();
        for (a, b) in &self.0 {
            *indegree.entry(b.as_str()).or_insert(0usize) += 1;
            neighbors
                .entry(a.as_str())
                .or_insert_with(Vec::new)
                .push(b.as_str());
        }
        let mut layer = nodes
            .iter()
            .copied()
            .filter(|k| !indegree.contains_key(k))
            .collect::<BTreeSet<_>>();
        let mut col = 0;
        while !nodes.is_empty() {
            if layer.is_empty() {
                layer.extend(nodes.first().copied())
            }
            for (row, n) in std::mem::take(&mut layer).into_iter().enumerate() {
                nodes.remove(n);
                positions.insert(n, (20 + 180 * col, 30 + 90 * row));
                for &child in neighbors.get(n).into_iter().flatten() {
                    if let Some(count) = indegree.get_mut(child) {
                        *count -= 1;
                        if *count == 0 && nodes.contains(child) {
                            layer.insert(child);
                        }
                    }
                }
            }
            col += 1
        }
        positions
    }
    pub fn drawing(&self) -> (Value, String) {
        let positions = self.layout();
        let mut elements = vec![];
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}">"#,
            positions.values().map(|p| p.0 + 180).max().unwrap_or(180),
            positions.values().map(|p| p.1 + 90).max().unwrap_or(90)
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

pub fn render(source: &str) -> Option<String> {
    let mut clean = String::new();
    for line in source.lines() {
        let lower = line.trim().to_ascii_lowercase();
        if lower.starts_with("click ") || lower.starts_with("%%") || lower.contains("<script") {
            continue;
        }
        if lower.contains(['<', '>'])
            && (lower.contains("</") || lower.contains("<!") || lower.contains("<svg"))
        {
            return None;
        }
        if [
            "javascript:",
            "url(",
            "@import",
            "</style",
            "onload=",
            "onerror=",
            "foreignobject",
            "data:",
            "\\",
            "---\n",
        ]
        .iter()
        .any(|t| lower.contains(t))
        {
            return None;
        }
        clean.push_str(line);
        clean.push('\n');
    }
    let head = clean.split_whitespace().next()?;
    if !matches!(
        head,
        "graph"
            | "flowchart"
            | "sequenceDiagram"
            | "stateDiagram"
            | "stateDiagram-v2"
            | "erDiagram"
            | "classDiagram"
    ) {
        return None;
    }
    let svg = mermaid_rs_renderer::render(&clean).ok()?;
    let doc = roxmltree::Document::parse(&svg).ok()?;
    for n in doc.descendants().filter(|n| n.is_element()) {
        if !matches!(
            n.tag_name().name(),
            "svg"
                | "g"
                | "defs"
                | "marker"
                | "path"
                | "circle"
                | "ellipse"
                | "rect"
                | "text"
                | "tspan"
                | "line"
                | "polyline"
                | "polygon"
                | "style"
                | "clipPath"
                | "title"
                | "desc"
                | "linearGradient"
                | "stop"
                | "use"
        ) {
            return None;
        }
        for a in n.attributes() {
            let k = a.name().to_ascii_lowercase();
            if k.starts_with("on") || k == "href" && !a.value().starts_with('#') {
                return None;
            }
        }
    }
    Some(svg)
}
#[test]
fn diagrams() {
    for s in [
        "flowchart LR\nsubgraph One\nA[Hello] -->|ok| B\nend\nstyle A fill:#ffeecc",
        "graph TD\nA --> B",
        "sequenceDiagram\nAlice->>Bob: Hello",
        "stateDiagram-v2\n[*] --> Idle",
        "erDiagram\nUSER ||--o{ POST : owns",
        "classDiagram\nAnimal <|-- Dog",
    ] {
        let svg = render(&format!(
            "{s}\n<script>alert(1)</script>\nclick A \"javascript:bad\""
        ))
        .unwrap_or_else(|| panic!("{s}"));
        assert!(svg.contains("<svg") && !svg.contains("alert") && !svg.contains("javascript:"));
    }
    assert!(render("graph LR\nA[<img onerror=bad>] --> B").is_none());
}
pub mod flow;
