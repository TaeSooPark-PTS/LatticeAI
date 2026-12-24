use super::*;
#[derive(Default)]
pub struct Flow {
    pub warnings: Vec<String>,
    direction: String,
    nodes: BTreeMap<String, (String, String, String)>,
    edges: BTreeMap<(String, String), (String, bool)>,
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn split_outer(text: &str, delimiter: char) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    let mut label = false;
    text.split(move |c| {
        match c {
            '|' if depth == 0 => label = !label,
            '[' | '(' | '{' if !label => depth += 1,
            ']' | ')' | '}' if !label => depth = depth.saturating_sub(1),
            _ => (),
        }
        depth == 0 && !label && c == delimiter
    })
}
/// Removes one bracket pair that wraps the whole label, as in `([stadium])` or `[(cylinder)]`.
fn unwrap(label: &str, open: char, close: char) -> &str {
    let Some(inner) = label.strip_prefix(open).and_then(|s| s.strip_suffix(close)) else {
        return label;
    };
    let mut depth = 0usize;
    for c in inner.chars() {
        if c == open {
            depth += 1;
        } else if c == close {
            let Some(left) = depth.checked_sub(1) else {
                return label;
            };
            depth = left;
        }
    }
    inner
}
impl Flow {
    fn nodes(&mut self, raw: &str, group: &str) -> Option<Vec<String>> {
        let names = split_outer(raw, '&')
            .take(513)
            .map(|s| self.node(s, group))
            .collect::<Option<Vec<_>>>()?;
        (names.len() <= 512 && self.nodes.len() <= 512).then_some(names)
    }
    fn node(&mut self, raw: &str, group: &str) -> Option<String> {
        let raw = raw.trim();
        let at = raw.find(['[', '(', '{']).unwrap_or(raw.len());
        let name = id(&raw[..at])?;
        let (kind, label) = match &raw[at..] {
            "" if self.nodes.contains_key(&name) => return Some(name),
            "" => ("rectangle", name.as_str()),
            s if s.starts_with('[') => {
                let label = s.strip_prefix('[')?.strip_suffix(']')?;
                ("rectangle", unwrap(unwrap(label, '(', ')'), '[', ']'))
            }
            s if s.starts_with('(') => {
                let label = s.trim_start_matches('(').trim_end_matches(')');
                ("ellipse", unwrap(label, '[', ']'))
            }
            s => {
                let label = s.strip_prefix('{')?.strip_suffix('}')?;
                ("diamond", unwrap(label, '{', '}'))
            }
        };
        self.nodes.insert(
            name.clone(),
            (kind.into(), label.trim_matches('"').into(), group.into()),
        );
        Some(name)
    }
    pub fn parse(source: &str) -> Option<Self> {
        let mut flow = Self {
            direction: "LR".into(),
            ..Self::default()
        };
        let mut group = "";
        for line in source
            .lines()
            .filter(|s| !s.trim_start().starts_with("%%"))
            .flat_map(|s| split_outer(s, ';'))
            .map(str::trim)
        {
            if line.is_empty()
                || line.starts_with("%%")
                || line.starts_with("click ")
                || line.to_lowercase().contains("<script")
            {
                continue;
            }
            if let Some(kind @ ("style" | "classDef" | "class" | "linkStyle")) =
                line.split_whitespace().next()
            {
                flow.warnings.push(format!("ignored {kind}"));
                continue;
            }
            if let Some(dir) = line
                .strip_prefix("flowchart ")
                .or_else(|| line.strip_prefix("graph "))
            {
                if !matches!(dir, "LR" | "RL" | "TD" | "TB" | "BT") {
                    return None;
                }
                flow.direction = dir.into();
                continue;
            }
            if let Some(g) = line.strip_prefix("subgraph ") {
                group = g;
                continue;
            }
            if line == "end" {
                group = "";
                continue;
            }
            let line = line.replace("==>", "-->").replace("-.->", "-->");
            let mut rest = line.as_str();
            let mut a: Option<Vec<String>> = None;
            let mut arrow = true;
            loop {
                let at = rest
                    .match_indices("--")
                    .find(|(i, _)| rest[*i..].starts_with("-->") || rest[*i..].starts_with("---"))
                    .map(|(i, _)| i);
                let b = &rest[..at.unwrap_or(rest.len())];
                let (label, b) = if let Some(rest) = b.trim().strip_prefix('|') {
                    rest.split_once('|')?
                } else {
                    ("", b)
                };

                let b = flow.nodes(b, group)?;
                if let Some(previous) = a.take() {
                    if flow.edges.len() + previous.len() * b.len() > 8192 {
                        return None;
                    }
                    for from in previous {
                        for to in &b {
                            flow.edges
                                .insert((from.clone(), to.clone()), (label.into(), arrow));
                        }
                    }
                }
                a = Some(b);
                let Some(at) = at else {
                    break;
                };
                arrow = rest[at..].starts_with("-->");
                rest = &rest[at + 3..];
            }
        }
        (!flow.nodes.is_empty() || !flow.warnings.is_empty()).then_some(flow)
    }
    pub fn layout(&self) -> BTreeMap<String, (usize, usize)> {
        let graph = Graph(self.edges.keys().cloned().collect());
        let mut layout = graph.layout();
        for k in self.nodes.keys() {
            let y = layout.len() * 90 + 30;
            layout.entry(k).or_insert((20, y));
        }
        let max = layout.values().map(|p| p.0).max().unwrap_or(20);
        layout
            .into_iter()
            .map(|(k, (x, y))| {
                (
                    k.into(),
                    match self.direction.as_str() {
                        "TD" | "TB" => (20 + (y - 30) * 2, 30 + (x - 20) / 2),
                        "BT" => (20 + (y - 30) * 2, 30 + (max - x) / 2),
                        "RL" => (20 + max - x, y),
                        _ => (x, y),
                    },
                )
            })
            .collect()
    }
    pub fn draw(&self) -> (Value, String) {
        let positions = self.layout();
        let mut elements = vec![];
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}"><defs><marker id="tip" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto"><path d="M0 0L8 4L0 8Z"/></marker></defs>"#,
            positions.values().map(|p| p.0 + 160).max().unwrap_or(0),
            positions.values().map(|p| p.1 + 70).max().unwrap_or(0)
        );
        for (i, ((a, b), (label, arrow))) in self.edges.iter().enumerate() {
            let (x, y) = positions[a];
            let (u, v) = positions[b];
            let (x, y, u, v) = match self.direction.as_str() {
                "TD" | "TB" => (x + 70, y + 44, u + 70, v),
                "BT" => (x + 70, y, u + 70, v + 44),
                "RL" => (x, y + 22, u + 140, v + 22),
                _ => (x + 140, y + 22, u, v + 22),
            };
            let kind = if *arrow { "arrow" } else { "line" };
            let marker = if *arrow {
                r#" marker-end="url(#tip)""#
            } else {
                ""
            };
            elements.push(json!({"id":format!("edge-{i}"),"type":kind,"x":x,"y":y,"points":[[0,0],[u as i64-x as i64,v as i64-y as i64]],"startBinding":{"elementId":a},"endBinding":{"elementId":b},"label":label}));
            svg.push_str(&format!(r#"<path d="M{x} {y}L{u} {v}" stroke="black"{marker}/><text x="{}" y="{}">{}</text>"#,(x+u)/2,(y+v)/2-3,escape(label)));
        }
        for (name, (kind, label, group)) in &self.nodes {
            let (x, y) = positions[name];
            let groups = if group.is_empty() {
                vec![]
            } else {
                vec![group]
            };
            elements.push(json!({"id":name,"type":kind,"x":x,"y":y,"width":140,"height":44,"groupIds":groups,"label":label}));
            elements.push(json!({"id":format!("label-{name}"),"type":"text","x":x+10,"y":y+10,"text":label,"groupIds":groups}));
            let shape = match kind.as_str() {
                "ellipse" => r#"<ellipse cx="70" cy="22" rx="70" ry="22"/>"#,
                "diamond" => r#"<path d="M0 22L70 0L140 22L70 44Z"/>"#,
                _ => r#"<rect width="140" height="44"/>"#,
            };
            svg.push_str(&format!(r#"<g transform="translate({x} {y})"><text y="-6">{}</text><g fill="white" stroke="black">{shape}</g><text x="70" y="27" text-anchor="middle">{}</text></g>"#,escape(group),escape(label)))
        }
        svg.push_str("</svg>");
        (
            json!({"type":"excalidraw","version":2,"direction":self.direction,"elements":elements}),
            svg,
        )
    }
}
#[test]
fn safe() {
    let f =
        Flow::parse("graph TD\nZ[<script>] --> A\nZ[서울] -->|a&b| A\n<script>alert(1)</script>")
            .unwrap();
    assert!(f.layout()["Z"].1 < f.layout()["A"].1);
    let svg = f.draw().1;
    assert!(!svg.contains("script"));
    assert!(svg.contains("a&amp;b"));
}

pub fn to_mermaid(value: &Value) -> Option<String> {
    let direction = value["direction"].as_str().unwrap_or("LR");
    if !matches!(direction, "TD" | "TB" | "LR" | "RL" | "BT") {
        return None;
    }
    let mut result = format!("flowchart {direction}\n");
    let nodes = value["elements"].as_array()?;
    let safe = |s: &str| {
        !s.contains([
            '<', '>', '\n', '\r', '|', ';', '[', ']', '{', '}', '(', ')', '"',
        ])
    };
    for node in nodes {
        let kind = node["type"].as_str()?;
        if !matches!(kind, "ellipse" | "rectangle" | "diamond") {
            continue;
        }
        let name = id(node["id"].as_str()?)?;
        let label = node["label"]
            .as_str()
            .or_else(|| {
                nodes
                    .iter()
                    .find(|n| n["type"] == "text" && n["containerId"] == node["id"])
                    .and_then(|n| n["text"].as_str())
            })
            .unwrap_or(&name);
        if !safe(label) {
            return None;
        }
        let group = node["groupIds"].get(0).and_then(Value::as_str);
        if let Some(group) = group {
            result.push_str(&format!("subgraph {}\n", id(group)?))
        }
        let (a, b) = match kind {
            "ellipse" => ("((", "))"),
            "diamond" => ("{", "}"),
            _ => ("[", "]"),
        };
        result.push_str(&format!("{name}{a}{label}{b}\n"));
        if group.is_some() {
            result.push_str("end\n")
        }
    }
    for edge in nodes
        .iter()
        .filter(|n| n["type"] == "arrow" || n["type"] == "line")
    {
        let a = id(edge["startBinding"]["elementId"].as_str()?)?;
        let b = id(edge["endBinding"]["elementId"].as_str()?)?;
        let label = edge["label"].as_str().unwrap_or_default();
        if !safe(label) {
            return None;
        }
        let label = if label.is_empty() {
            String::new()
        } else {
            format!("|{label}|")
        };
        let connector = if edge["type"] == "line" { "---" } else { "-->" };
        result.push_str(&format!("{a} {connector}{label} {b}\n"))
    }
    Flow::parse(&result)?;
    Some(result)
}
#[test]
fn labels() {
    let source = "flowchart TD\nsubgraph one\nZ[서울] -->|기차| A((부산))\nend";
    let first = Flow::parse(source).unwrap().draw().0;
    let second = Flow::parse(&to_mermaid(&first).unwrap()).unwrap().draw().0;
    assert_eq!(first, second)
}
#[test]
fn shape_brackets_stay_out_of_labels() {
    let source = "flowchart LR\nA([대시보드]) --> B[(DB)]\nC[[작업]] --> D{{준비}}\nE[(주) 회사 (본사)] --> F((끝))";
    let flow = Flow::parse(source).unwrap();
    let labels: Vec<_> = flow
        .nodes
        .values()
        .map(|(kind, label, _)| (kind.as_str(), label.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            ("ellipse", "대시보드"),
            ("rectangle", "DB"),
            ("rectangle", "작업"),
            ("diamond", "준비"),
            ("rectangle", "(주) 회사 (본사)"),
            ("ellipse", "끝"),
        ]
    );
}
