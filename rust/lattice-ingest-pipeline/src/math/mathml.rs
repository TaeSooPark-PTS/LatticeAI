use super::element::Element;
use super::symbols::{accent_above, accent_below, characters, is_function};
use super::{boxed, limits, note, row, scripted, styled, MathNote, Node};

/// Reads a `math` element of MathML.
pub(super) fn read(math: &Element) -> (Node, Vec<MathNote>) {
    let mut notes = Vec::new();
    let tree = row(all(&math.children, &mut notes));
    (tree, notes)
}

fn all(elements: &[Element], notes: &mut Vec<MathNote>) -> Vec<Node> {
    let mut output = Vec::new();
    for element in elements {
        match convert(element, notes) {
            // WHY: MathML editors wrap parts in rows freely, so only written groups count.
            Some(Node::Row(parts)) => output.extend(parts),
            Some(node) => output.push(node),
            None => {}
        }
    }
    output
}

fn part(element: Option<&Element>, notes: &mut Vec<MathNote>) -> Node {
    element
        .and_then(|element| convert(element, notes))
        .unwrap_or(Node::Row(Vec::new()))
}

fn present(element: Option<&Element>, notes: &mut Vec<MathNote>) -> Option<Node> {
    let element =
        element.filter(|element| !matches!(element.name.as_str(), "none" | "mprescripts"))?;
    Some(part(Some(element), notes))
}

/// The mark that an element puts on a base, as its text.
fn mark(element: Option<&Element>) -> &str {
    element
        .filter(|element| matches!(element.name.as_str(), "mo" | "mi" | "mtext"))
        .map_or("", |element| element.text.trim())
}

fn letters(element: &Element) -> Node {
    let text = element.text.trim();
    let word = text.len() > 1 && text.bytes().all(|byte| byte.is_ascii_alphabetic());
    let node = if is_function(text) {
        Node::Function(text.into())
    } else if word {
        Node::Identifier(text.into())
    } else {
        row(characters(text))
    };
    let font = match element.attribute("mathvariant") {
        Some("normal") if text.len() == 1 && element.name == "mi" => "mathrm",
        Some("bold") => "mathbf",
        Some("bold-italic") => "boldsymbol",
        Some("double-struck") => "mathbb",
        Some("script" | "bold-script") => "mathcal",
        Some("fraktur" | "bold-fraktur") => "mathfrak",
        Some("sans-serif") => "mathsf",
        Some("monospace") => "mathtt",
        _ => return node,
    };
    styled(font, node)
}

fn matrix(element: &Element, notes: &mut Vec<MathNote>) -> Node {
    let rows = element
        .children
        .iter()
        .filter(|row| matches!(row.name.as_str(), "mtr" | "mlabeledtr"))
        .map(|line| {
            let labels = usize::from(line.name == "mlabeledtr");
            line.children
                .iter()
                .skip(labels)
                .map(|cell| row(all(&cell.children, notes)))
                .collect()
        })
        .collect();
    Node::Matrix {
        kind: "matrix".into(),
        columns: None,
        rows,
    }
}

fn convert(element: &Element, notes: &mut Vec<MathNote>) -> Option<Node> {
    let at = |index: usize| element.children.get(index);
    Some(match element.name.as_str() {
        "mi" | "mo" | "mn" => letters(element),
        "mtext" | "ms" => {
            let text = element.text.trim();
            if text.is_empty() {
                return None;
            }
            Node::Text(text.into())
        }
        "mspace" | "annotation" | "annotation-xml" | "none" | "mprescripts" | "maligngroup"
        | "malignmark" => return None,
        "semantics" | "maction" => part(at(0), notes),
        "mrow" | "mstyle" | "mpadded" | "merror" | "math" => row(all(&element.children, notes)),
        "mphantom" => styled("phantom", row(all(&element.children, notes))),
        "mfrac" => {
            let bar = element
                .attribute("linethickness")
                .is_none_or(|width| !width.starts_with('0'));
            Node::Fraction {
                kind: if bar { "frac" } else { "atop" }.into(),
                over: Box::new(part(at(0), notes)),
                under: Box::new(part(at(1), notes)),
            }
        }
        "msqrt" => Node::Root {
            index: None,
            body: boxed(all(&element.children, notes)),
        },
        "mroot" => Node::Root {
            index: Some(Box::new(part(at(1), notes))),
            body: Box::new(part(at(0), notes)),
        },
        "msub" | "msup" | "msubsup" => {
            let base = part(at(0), notes);
            let (sub, sup) = match element.name.as_str() {
                "msub" => (at(1), None),
                "msup" => (None, at(1)),
                _ => (at(1), at(2)),
            };
            let sub = present(sub, notes);
            scripted(base, sub, present(sup, notes))
        }
        "munder" | "mover" | "munderover" => {
            let base = part(at(0), notes);
            let (under, over) = match element.name.as_str() {
                "munder" => (at(1), None),
                "mover" => (None, at(1)),
                _ => (at(1), at(2)),
            };
            match (accent_below(mark(under)), accent_above(mark(over))) {
                (Some(name), _) if over.is_none() => styled(name, base),
                (_, Some(name)) if under.is_none() => styled(name, base),
                _ => {
                    let under = present(under, notes);
                    limits(base, under, present(over, notes))
                }
            }
        }
        "mmultiscripts" => {
            let split = element
                .children
                .iter()
                .position(|child| child.name == "mprescripts")
                .unwrap_or(element.children.len());
            let (after, before) = element.children.split_at(split);
            let mut node = part(after.first(), notes);
            for pair in after.get(1..).unwrap_or_default().chunks(2) {
                node = script(node, pair, notes);
            }
            let mut parts = Vec::new();
            for pair in before.get(1..).unwrap_or_default().chunks(2) {
                parts.push(script(Node::Row(Vec::new()), pair, notes));
            }
            parts.push(node);
            row(parts)
        }
        "mfenced" => {
            let separator = element.attribute("separators").unwrap_or(",").trim();
            let mut parts = Vec::new();
            for (index, child) in element.children.iter().enumerate() {
                if index > 0 {
                    let mark = separator
                        .chars()
                        .nth(index - 1)
                        .or(separator.chars().last());
                    parts.extend(mark.into_iter().flat_map(|ch| characters(&ch.to_string())));
                }
                parts.push(part(Some(child), notes));
            }
            Node::Fenced {
                open: bracket(element.attribute("open").unwrap_or("(")),
                close: bracket(element.attribute("close").unwrap_or(")")),
                body: boxed(parts),
            }
        }
        "menclose" => {
            let body = row(all(&element.children, notes));
            match element.attribute("notation") {
                Some("box" | "roundedbox") => styled("boxed", body),
                Some("updiagonalstrike") => styled("cancel", body),
                Some("top") => styled("overline", body),
                Some("bottom") => styled("underline", body),
                Some("radical") => Node::Root {
                    index: None,
                    body: Box::new(body),
                },
                _ => {
                    unknown(element, notes);
                    body
                }
            }
        }
        "mtable" => matrix(element, notes),
        _ => {
            unknown(element, notes);
            let mut parts = characters(&element.text);
            parts.extend(all(&element.children, notes));
            row(parts)
        }
    })
}

fn unknown(element: &Element, notes: &mut Vec<MathNote>) {
    note(
        notes,
        MathNote::UnknownElement {
            name: element.name.clone(),
        },
    );
}

/// The first character of a bracket as the tree writes it.
pub(super) fn bracket(text: &str) -> String {
    match characters(text.trim()).into_iter().next() {
        Some(Node::Operator(text) | Node::Identifier(text)) => text,
        _ => String::new(),
    }
}

fn script(base: Node, pair: &[Element], notes: &mut Vec<MathNote>) -> Node {
    let sub = present(pair.first(), notes);
    scripted(base, sub, present(pair.get(1), notes))
}
