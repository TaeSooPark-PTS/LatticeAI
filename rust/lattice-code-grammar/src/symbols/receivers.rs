use std::collections::{BTreeSet, HashMap, HashSet};

use super::defs::{children, text};
use crate::{CodeLanguage, Node};

/// Stands for a type parameter, whose values only have the methods of traits.
pub(crate) const OPEN_TYPE: &str = "_";

/// Declared types of the variables of one function.
///
/// A name bound twice keeps the types of both bindings. A name bound once without a visible
/// type stays unknown, whatever its other bindings say.
#[derive(Default)]
pub(super) struct Variables {
    known: HashMap<String, BTreeSet<String>>,
    unknown: HashSet<String>,
    generic: HashSet<String>,
}

impl Variables {
    /// Starts the variables of a nested function, which sees outer type parameters.
    pub(super) fn nested(&self) -> Self {
        Self {
            generic: self.generic.clone(),
            ..Self::default()
        }
    }

    pub(super) fn is_generic(&self, name: &str) -> bool {
        self.generic.contains(name)
    }

    pub(super) fn types(&self, name: &str) -> Option<Vec<String>> {
        let types = self.known.get(name)?;
        let named = |name: &String| {
            if self.generic.contains(name) {
                OPEN_TYPE.to_string()
            } else {
                name.clone()
            }
        };
        let open = self.unknown.contains(name) || types.is_empty();
        (!open).then(|| types.iter().map(named).collect())
    }

    /// Whether a bare name means a variable here.
    pub(super) fn is_bound(&self, name: &str) -> bool {
        self.known.contains_key(name) || self.unknown.contains(name)
    }

    fn bind(&mut self, pattern: Node<'_>, types: Option<Vec<String>>, source: &str) {
        let simple = match pattern.kind() {
            "mut_pattern" => pattern.named_child(1).or_else(|| pattern.named_child(0)),
            _ => Some(pattern),
        };
        match (simple, types) {
            (Some(name), Some(types)) if name.kind() == "identifier" => {
                self.known
                    .entry(text(name, source).to_string())
                    .or_default()
                    .extend(types);
            }
            _ => {
                let mut pending = vec![pattern];
                while let Some(node) = pending.pop() {
                    if matches!(node.kind(), "identifier" | "shorthand_field_identifier") {
                        self.unknown.insert(text(node, source).to_string());
                    }
                    pending.extend(children(node));
                }
            }
        }
    }

    /// Records the bindings a Rust node introduces.
    pub(super) fn observe(&mut self, node: Node<'_>, container: Option<&str>, source: &str) {
        match node.kind() {
            "type_parameters" => {
                for parameter in children(node) {
                    let name = parameter
                        .child_by_field_name("name")
                        .or_else(|| parameter.child_by_field_name("left"))
                        .unwrap_or(parameter);
                    self.generic.insert(text(name, source).to_string());
                }
            }
            "parameter" => {
                let types = node
                    .child_by_field_name("type")
                    .and_then(|ty| declared(ty, container, source));
                if let Some(pattern) = node.child_by_field_name("pattern") {
                    self.bind(pattern, types, source);
                }
            }
            "let_declaration" => {
                let types = match node.child_by_field_name("type") {
                    Some(ty) => declared(ty, container, source),
                    None => node
                        .child_by_field_name("value")
                        .and_then(|value| constructed(value, container, source)),
                };
                if let Some(pattern) = node.child_by_field_name("pattern") {
                    self.bind(pattern, types, source);
                }
            }
            "for_expression" | "let_condition" => {
                if let Some(pattern) = node.child_by_field_name("pattern") {
                    self.bind(pattern, None, source);
                }
            }
            "match_pattern" => self.bind(node, None, source),
            "closure_parameters" => {
                for parameter in children(node) {
                    if parameter.kind() != "parameter" {
                        self.bind(parameter, None, source);
                    }
                }
            }
            _ => {}
        }
    }
}

fn type_names(root: Node<'_>, source: &str, out: &mut Vec<String>) {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if matches!(node.kind(), "type_identifier" | "primitive_type") {
            out.push(text(node, source).to_string());
        }
        pending.extend(children(node));
    }
}

/// Type names of a declared type, or `None` when it depends on an associated type.
fn declared(ty: Node<'_>, container: Option<&str>, source: &str) -> Option<Vec<String>> {
    let written = text(ty, source);
    let associated = written.contains("Self::") || written.contains(" as ");
    let inferred = written
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|word| word == "_");
    if associated || inferred {
        return None;
    }
    let mut names = Vec::new();
    type_names(ty, source, &mut names);
    for name in &mut names {
        if name == "Self" {
            *name = container?.to_string();
        }
    }
    (!names.is_empty()).then_some(names)
}

/// The type a struct literal or a conventional constructor yields.
fn constructed(value: Node<'_>, container: Option<&str>, source: &str) -> Option<Vec<String>> {
    let name = match value.kind() {
        "reference_expression" => {
            return constructed(value.child_by_field_name("value")?, container, source);
        }
        "string_literal" | "raw_string_literal" => return Some(vec!["str".into()]),
        "struct_expression" => value.child_by_field_name("name")?,
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            let method = function.child_by_field_name("name")?;
            if function.kind() != "scoped_identifier" || text(method, source) != "new" {
                return None;
            }
            function.child_by_field_name("path")?
        }
        _ => return None,
    };
    let written = text(name, source);
    if written.contains(['<', '>']) {
        return None;
    }
    let name = written.rsplit("::").next().unwrap_or(written);
    if matches!(
        name,
        "Arc" | "Rc" | "Box" | "Mutex" | "RwLock" | "Pin" | "Cell" | "RefCell"
    ) {
        return None;
    }
    let name = if name == "Self" { container? } else { name };
    name.starts_with(char::is_uppercase)
        .then(|| vec![name.to_string()])
}

/// Types named by the fields of a Rust struct, or by the target of a type alias.
pub(super) fn field_types(
    node: Node<'_>,
    language: CodeLanguage,
    source: &str,
) -> Vec<(String, Vec<String>)> {
    if language != CodeLanguage::Rust {
        return Vec::new();
    }
    let generic: Vec<&str> = node
        .child_by_field_name("type_parameters")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .map(|parameter| {
            text(
                parameter.child_by_field_name("name").unwrap_or(parameter),
                source,
            )
        })
        .collect();
    let names = |node: Node<'_>| {
        let mut names = declared(node, None, source).unwrap_or_default();
        for name in &mut names {
            if generic.contains(&name.as_str()) {
                *name = OPEN_TYPE.to_string();
            }
        }
        names
    };
    if node.kind() == "type_item" {
        let target = node.child_by_field_name("type").map(names);
        return target
            .map(|names| (String::new(), names))
            .into_iter()
            .collect();
    }
    let Some(body) = node
        .child_by_field_name("body")
        .filter(|_| matches!(node.kind(), "struct_item" | "union_item"))
    else {
        return Vec::new();
    };
    children(body)
        .into_iter()
        .filter_map(|field| {
            let name = field.child_by_field_name("name")?;
            let ty = field.child_by_field_name("type")?;
            Some((text(name, source).to_string(), names(ty)))
        })
        .collect()
}
