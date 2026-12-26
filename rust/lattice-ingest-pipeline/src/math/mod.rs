//! Formulas of documents as one syntax tree, whatever notation the document uses.
//!
//! LaTeX, MathML and Office math are read into [`Node`] and written back as normalized LaTeX.
//! The source text of every formula is kept unchanged beside its tree.

mod element;
mod latex;
mod markup;
mod mathml;
mod meaning;
mod omml;
mod symbols;
mod write;

#[cfg(test)]
mod tests;

pub(crate) use element::Element;
pub use latex::parse_latex;
pub use markup::{extract_math, Markup};
pub(crate) use meaning::{attach, Piece};
pub use meaning::{find_meaning, find_symbol, symbols, Meaning, SymbolMatch};
pub(crate) use omml::office_math;
pub use write::to_latex;

use serde::{Deserialize, Serialize};

/// Part of a formula.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Node {
    Row(Vec<Node>),
    /// A variable or constant, such as `x`, `α` or `kg`.
    Identifier(String),
    Number(String),
    /// An operator, relation, bracket or arrow as its Unicode character.
    Operator(String),
    /// A named function, such as `sin` or `lim`.
    Function(String),
    Text(String),
    /// Spacing or a layout switch, as its LaTeX command.
    Space(String),
    Fraction {
        /// The LaTeX command: `frac`, `binom` or a variant of them.
        kind: String,
        over: Box<Node>,
        under: Box<Node>,
    },
    Root {
        index: Option<Box<Node>>,
        body: Box<Node>,
    },
    Script {
        base: Box<Node>,
        sub: Option<Box<Node>>,
        sup: Option<Box<Node>>,
    },
    /// Parts set directly below or above a base.
    Limits {
        base: Box<Node>,
        under: Option<Box<Node>>,
        over: Option<Box<Node>>,
    },
    Fenced {
        /// Brackets as characters. An empty text is an invisible bracket.
        open: String,
        close: String,
        body: Box<Node>,
    },
    /// A mark or a font on a body, named by its LaTeX command: `hat`, `overline`, `mathbf`.
    Styled {
        name: String,
        body: Box<Node>,
    },
    Matrix {
        /// The LaTeX environment, such as `pmatrix` or `aligned`.
        kind: String,
        /// The column description of an `array`.
        columns: Option<String>,
        rows: Vec<Vec<Node>>,
    },
    /// LaTeX kept as written because it has no meaning in this tree.
    Raw(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MathFormat {
    Latex,
    MathMl,
    Omml,
}

/// Something in a formula that the tree could not express. The source text still holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MathNote {
    UnknownCommand {
        name: String,
    },
    UnknownElement {
        name: String,
    },
    /// The formula could not be read and only its source text is kept. Without a source text, a
    /// whole part of the document could not be read.
    Unreadable,
}

/// Where a formula was found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MathPlace {
    /// The package part, such as `word/document.xml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The paragraph of an Office part, counted from zero in document order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paragraph: Option<u32>,
    /// First and last byte position of the source text in its file or part, end excluded.
    pub range: (usize, usize),
}

/// One formula of a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Math {
    pub format: MathFormat,
    /// Set on a line of its own.
    pub display: bool,
    /// The formula exactly as the document writes it, with its delimiters.
    pub source: String,
    pub latex: String,
    pub tree: Node,
    /// The name that the document refers to it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub place: MathPlace,
    /// What the text next to the formulas says its symbols stand for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meanings: Vec<Meaning>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<MathNote>,
}

const MAX_DEPTH: usize = 64;

impl Math {
    /// A formula or a part that could not be read.
    pub(crate) fn unreadable(format: MathFormat, source: &str, place: MathPlace) -> Self {
        Self {
            format,
            display: false,
            source: source.to_string(),
            latex: String::new(),
            tree: Node::Raw(String::new()),
            label: None,
            place,
            meanings: Vec::new(),
            notes: vec![MathNote::Unreadable],
        }
    }
}

/// Joins parts, without a row around a single one.
fn row(mut parts: Vec<Node>) -> Node {
    match parts.pop() {
        Some(only) if parts.is_empty() => only,
        Some(last) => {
            parts.push(last);
            Node::Row(parts)
        }
        None => Node::Row(parts),
    }
}

fn boxed(parts: Vec<Node>) -> Box<Node> {
    Box::new(row(parts))
}

fn styled(name: &str, body: Node) -> Node {
    Node::Styled {
        name: name.to_string(),
        body: Box::new(body),
    }
}

fn scripted(base: Node, sub: Option<Node>, sup: Option<Node>) -> Node {
    if sub.is_none() && sup.is_none() {
        return base;
    }
    Node::Script {
        base: Box::new(base),
        sub: sub.map(Box::new),
        sup: sup.map(Box::new),
    }
}

/// Sets parts below and above a base the way LaTeX does: large operators and functions such as
/// `lim` take them as scripts, everything else as limits.
fn limits(base: Node, under: Option<Node>, over: Option<Node>) -> Node {
    let movable = match &base {
        Node::Operator(text) => "∑∏∐⋃⋂⨁⨂⋁⋀".contains(text.as_str()),
        Node::Function(name) => !name.ends_with('*'),
        _ => false,
    };
    if under.is_none() && over.is_none() {
        return base;
    }
    let (under, over) = (under.map(Box::new), over.map(Box::new));
    match base {
        Node::Limits {
            base,
            under: inner_under,
            over: None,
        } if under.is_none() && over.is_some() => Node::Limits {
            base,
            under: inner_under,
            over,
        },
        base if movable => Node::Script {
            base: Box::new(base),
            sub: under,
            sup: over,
        },
        base => Node::Limits {
            base: Box::new(base),
            under,
            over,
        },
    }
}

fn note(notes: &mut Vec<MathNote>, note: MathNote) {
    if !notes.contains(&note) {
        notes.push(note);
    }
}
