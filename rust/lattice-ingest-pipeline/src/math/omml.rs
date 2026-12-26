use super::element::Element;
use super::mathml::bracket;
use super::symbols::{accent_above, accent_below, characters, is_function};
use super::{
    boxed, limits, note, row, scripted, styled, to_latex, Math, MathFormat, MathNote, MathPlace,
    Node,
};

/// Reads an `oMath` element of an Office document.
pub(crate) fn office_math(
    element: &Element,
    source: &str,
    display: bool,
    place: MathPlace,
) -> Math {
    let mut notes = Vec::new();
    let tree = row(all(&element.children, &mut notes));
    Math {
        format: MathFormat::Omml,
        display,
        source: source.to_string(),
        latex: to_latex(&tree),
        tree,
        label: None,
        place,
        meanings: Vec::new(),
        notes,
    }
}

/// The value of a property, such as `chr` in `naryPr`.
fn property<'a>(element: &'a Element, group: &str, name: &str) -> Option<&'a str> {
    let property = element.child(group)?.child(name)?;
    Some(property.attribute("val").unwrap_or(""))
}

/// Whether a switch is set. An empty value means that it is.
fn is_on(value: Option<&str>) -> bool {
    value.is_some_and(|value| !matches!(value, "0" | "off" | "false"))
}

fn part(element: &Element, name: &str, notes: &mut Vec<MathNote>) -> Node {
    element.child(name).map_or(Node::Row(Vec::new()), |child| {
        row(all(&child.children, notes))
    })
}

/// The look of a run: upright text, style and script.
type Look<'a> = (bool, &'a str, &'a str);

fn look(run: &Element) -> Look<'_> {
    (
        is_on(property(run, "rPr", "nor")),
        property(run, "rPr", "sty").unwrap_or("i"),
        property(run, "rPr", "scr").unwrap_or("roman"),
    )
}

fn run_text(run: &Element) -> String {
    run.children
        .iter()
        .filter(|child| child.name == "t")
        .map(|child| child.text.as_str())
        .collect()
}

fn letters(text: &str, (normal, style, script): Look<'_>) -> Vec<Node> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    if normal {
        return vec![Node::Text(text.into())];
    }
    let trimmed = text.trim();
    let is_word = trimmed.len() > 1 && trimmed.bytes().all(|byte| byte.is_ascii_alphabetic());
    let nodes = if style == "p" && is_function(trimmed) {
        vec![Node::Function(trimmed.into())]
    } else if style == "p" && is_word {
        vec![Node::Identifier(trimmed.into())]
    } else {
        characters(text)
    };
    let font = match (script, style) {
        ("double-struck", _) => "mathbb",
        ("script", _) => "mathcal",
        ("fraktur", _) => "mathfrak",
        ("sans-serif", _) => "mathsf",
        ("monospace", _) => "mathtt",
        (_, "b") => "mathbf",
        (_, "bi") => "boldsymbol",
        (_, "p") if trimmed.len() == 1 && trimmed.as_bytes()[0].is_ascii_alphabetic() => "mathrm",
        _ => return nodes,
    };
    if nodes.is_empty() {
        return nodes;
    }
    vec![styled(font, row(nodes))]
}

/// Converts parts in order. Word splits one number or word over several runs, so runs that look
/// alike are read as one.
fn all(elements: &[Element], notes: &mut Vec<MathNote>) -> Vec<Node> {
    let mut output = Vec::new();
    let mut pending: Option<(Look<'_>, String)> = None;
    for element in elements {
        match element.name.as_str() {
            "r" => {
                let look = look(element);
                let text = run_text(element);
                match &mut pending {
                    Some((known, joined)) if *known == look => joined.push_str(&text),
                    _ => {
                        if let Some((look, text)) = pending.replace((look, text)) {
                            output.extend(letters(&text, look));
                        }
                    }
                }
                continue;
            }
            "bookmarkStart" | "bookmarkEnd" | "proofErr" | "ctrlPr" | "argPr" | "del"
            | "moveFrom" | "Fallback" => continue,
            _ => {}
        }
        if let Some((look, text)) = pending.take() {
            output.extend(letters(&text, look));
        }
        match element.name.as_str() {
            "ins" | "moveTo" | "smartTag" | "sdt" | "sdtContent" | "AlternateContent"
            | "Choice" | "oMath" => output.extend(all(&element.children, notes)),
            _ => output.extend(convert(element, notes)),
        }
    }
    if let Some((look, text)) = pending {
        output.extend(letters(&text, look));
    }
    output
}

fn convert(element: &Element, notes: &mut Vec<MathNote>) -> Vec<Node> {
    let node = match element.name.as_str() {
        "f" => Node::Fraction {
            kind: if property(element, "fPr", "type") == Some("noBar") {
                "atop"
            } else {
                "frac"
            }
            .into(),
            over: Box::new(part(element, "num", notes)),
            under: Box::new(part(element, "den", notes)),
        },
        "rad" => {
            let index = part(element, "deg", notes);
            Node::Root {
                index: (index != Node::Row(Vec::new())).then(|| Box::new(index)),
                body: Box::new(part(element, "e", notes)),
            }
        }
        "sSub" | "sSup" | "sSubSup" => {
            let base = part(element, "e", notes);
            let sub = element.child("sub").map(|_| part(element, "sub", notes));
            let sup = element.child("sup").map(|_| part(element, "sup", notes));
            scripted(base, sub, sup)
        }
        "sPre" => {
            let before = Node::Script {
                base: Box::new(Node::Row(Vec::new())),
                sub: Some(Box::new(part(element, "sub", notes))),
                sup: Some(Box::new(part(element, "sup", notes))),
            };
            return vec![before, part(element, "e", notes)];
        }
        "nary" => return nary(element, notes),
        "d" => fenced(element, notes),
        "func" => {
            let name = match part(element, "fName", notes) {
                Node::Row(letters) => word(&letters).unwrap_or(Node::Row(letters)),
                name => name,
            };
            return vec![name, part(element, "e", notes)];
        }
        "limLow" | "limUpp" => {
            let base = match part(element, "e", notes) {
                Node::Row(letters) => word(&letters).unwrap_or(Node::Row(letters)),
                base => base,
            };
            let limit = Some(part(element, "lim", notes));
            if element.name == "limLow" {
                limits(base, limit, None)
            } else {
                limits(base, None, limit)
            }
        }
        "acc" => {
            let mark = property(element, "accPr", "chr").unwrap_or("\u{302}");
            let body = part(element, "e", notes);
            match accent_above(mark) {
                Some(name) => styled(name, body),
                None => limits(body, None, Some(row(characters(mark)))),
            }
        }
        "bar" => {
            let above = property(element, "barPr", "pos") == Some("top");
            let name = if above { "overline" } else { "underline" };
            styled(name, part(element, "e", notes))
        }
        "groupChr" => {
            let mark = property(element, "groupChrPr", "chr").unwrap_or("⏟");
            let above = property(element, "groupChrPr", "pos") == Some("top");
            let body = part(element, "e", notes);
            let known = if above {
                accent_above(mark)
            } else {
                accent_below(mark)
            };
            match known {
                Some(name) => styled(name, body),
                None if above => limits(body, None, Some(row(characters(mark)))),
                None => limits(body, Some(row(characters(mark))), None),
            }
        }
        "box" => part(element, "e", notes),
        "borderBox" => styled("boxed", part(element, "e", notes)),
        "phant" => {
            let body = part(element, "e", notes);
            if element
                .child("phantPr")
                .and_then(|look| look.child("show"))
                .is_some_and(|show| matches!(show.attribute("val"), Some("0" | "off" | "false")))
            {
                styled("phantom", body)
            } else {
                body
            }
        }
        "m" => Node::Matrix {
            kind: "matrix".into(),
            columns: None,
            rows: element
                .children
                .iter()
                .filter(|line| line.name == "mr")
                .map(|line| cells(line, notes))
                .collect(),
        },
        "eqArr" => Node::Matrix {
            kind: "aligned".into(),
            columns: None,
            rows: cells(element, notes)
                .into_iter()
                .map(|cell| vec![cell])
                .collect(),
        },
        name if name.ends_with("Pr") => return Vec::new(),
        name => {
            note(notes, MathNote::UnknownElement { name: name.into() });
            return all(&element.children, notes);
        }
    };
    vec![node]
}

fn cells(element: &Element, notes: &mut Vec<MathNote>) -> Vec<Node> {
    element
        .children
        .iter()
        .filter(|child| child.name == "e")
        .map(|child| row(all(&child.children, notes)))
        .collect()
}

/// The function that single letters spell.
fn word(letters: &[Node]) -> Option<Node> {
    let name: String = letters
        .iter()
        .map(|letter| match letter {
            Node::Identifier(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    is_function(&name).then_some(Node::Function(name))
}

fn nary(element: &Element, notes: &mut Vec<MathNote>) -> Vec<Node> {
    let sign = property(element, "naryPr", "chr").unwrap_or("∫");
    let hidden = |name| is_on(property(element, "naryPr", name));
    let sub = (!hidden("subHide")).then(|| part(element, "sub", notes));
    let sup = (!hidden("supHide")).then(|| part(element, "sup", notes));
    let base = row(characters(sign));
    let below = property(element, "naryPr", "limLoc") == Some("undOvr");
    let mut output = vec![if below {
        limits(base, sub, sup)
    } else {
        scripted(base, sub, sup)
    }];
    match part(element, "e", notes) {
        Node::Row(parts) if parts.is_empty() => {}
        body => output.push(body),
    }
    output
}

fn fenced(element: &Element, notes: &mut Vec<MathNote>) -> Node {
    let separator = property(element, "dPr", "sepChr").unwrap_or("|");
    let mut parts = Vec::new();
    let mut bodies = cells(element, notes);
    if bodies.len() == 1 {
        parts.extend(bodies.pop());
    }
    for (index, body) in bodies.into_iter().enumerate() {
        if index > 0 {
            parts.extend(characters(separator));
        }
        parts.push(body);
    }
    Node::Fenced {
        open: bracket(property(element, "dPr", "begChr").unwrap_or("(")),
        close: bracket(property(element, "dPr", "endChr").unwrap_or(")")),
        body: boxed(parts),
    }
}
