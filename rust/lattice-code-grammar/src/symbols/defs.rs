use super::SymbolKind;
use crate::{CodeLanguage, Node};

pub(super) struct Definition<'t> {
    pub kind: SymbolKind,
    pub name: String,
    pub aliases: Vec<String>,
    pub name_nodes: Vec<Node<'t>>,
    pub container: Option<String>,
    pub implements: Option<String>,
    pub exported: bool,
    pub has_base: bool,
}

impl<'t> Definition<'t> {
    fn named(kind: SymbolKind, node: Node<'t>, source: &str) -> Option<Self> {
        let name = text(node, source);
        (!name.is_empty()).then(|| Self {
            kind,
            name: name.to_string(),
            aliases: Vec::new(),
            name_nodes: vec![node],
            container: None,
            implements: None,
            exported: false,
            has_base: false,
        })
    }

    fn exported(mut self, exported: bool) -> Self {
        self.exported = exported;
        self
    }
}

pub(super) fn text<'s>(node: Node<'_>, source: &'s str) -> &'s str {
    source.get(node.start_byte()..node.end_byte()).unwrap_or("")
}

pub(super) fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    children(node)
        .into_iter()
        .find(|child| child.kind() == kind)
}

fn base_type_name(node: Node<'_>, source: &str) -> String {
    let mut node = node;
    loop {
        let inner = match node.kind() {
            "generic_type" | "reference_type" | "pointer_type" | "template_type" => node
                .child_by_field_name("type")
                .or_else(|| node.child_by_field_name("name"))
                .or_else(|| node.named_child(0)),
            "scoped_type_identifier" | "qualified_identifier" => node.child_by_field_name("name"),
            "parameter_list" => node.named_child(0),
            "parameter_declaration" => node.child_by_field_name("type"),
            _ => None,
        };
        match inner {
            Some(next) => node = next,
            None => return text(node, source).to_string(),
        }
    }
}

fn identifiers<'t>(root: Node<'t>, out: &mut Vec<Node<'t>>) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => out.push(node),
            "pair_pattern" => stack.extend(node.child_by_field_name("value")),
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(node.child_by_field_name("left"));
            }
            _ => stack.extend(children(node).into_iter().rev()),
        }
    }
}

fn several<'t>(
    kind: SymbolKind,
    nodes: Vec<Node<'t>>,
    source: &str,
    exported: bool,
) -> Option<Definition<'t>> {
    let mut nodes = nodes.into_iter();
    let mut definition = Definition::named(kind, nodes.next()?, source)?.exported(exported);
    for node in nodes {
        definition.aliases.push(text(node, source).to_string());
        definition.name_nodes.push(node);
    }
    Some(definition)
}

fn fields<'t>(node: Node<'t>, field: &str) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor)
        .filter(Node::is_named)
        .collect()
}

/// Reads the definition a node introduces. `outer` is the kind of the enclosing symbol.
pub(super) fn definition<'t>(
    language: CodeLanguage,
    node: Node<'t>,
    outer: SymbolKind,
    source: &str,
) -> Option<Definition<'t>> {
    match language {
        CodeLanguage::Rust => rust(node, outer, source),
        CodeLanguage::Python => python(node, outer, source),
        CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript => {
            script(node, outer, source)
        }
        CodeLanguage::Go => go(node, outer, source),
        CodeLanguage::Java => java(node, source),
        CodeLanguage::Cpp => cpp(node, outer, source),
        CodeLanguage::Json => None,
    }
}

fn rust<'t>(node: Node<'t>, outer: SymbolKind, source: &str) -> Option<Definition<'t>> {
    let kind = match node.kind() {
        "function_item" | "function_signature_item" if outer.is_type() => SymbolKind::Method,
        "function_item" | "function_signature_item" => SymbolKind::Function,
        "struct_item" | "enum_item" | "union_item" | "type_item" => SymbolKind::Type,
        "associated_type" => SymbolKind::Field,
        "trait_item" => SymbolKind::Trait,
        "const_item" | "static_item" => SymbolKind::Constant,
        "macro_definition" => SymbolKind::Macro,
        "mod_item" if node.child_by_field_name("body").is_some() => SymbolKind::Namespace,
        "impl_item" => {
            let target = node.child_by_field_name("type")?;
            let implements = node
                .child_by_field_name("trait")
                .map(|node| base_type_name(node, source));
            return Some(Definition {
                kind: SymbolKind::Impl,
                name: base_type_name(target, source),
                aliases: Vec::new(),
                name_nodes: Vec::new(),
                container: None,
                implements,
                exported: false,
                has_base: false,
            });
        }
        "macro_invocation" if outer.is_module() => {
            let mut names = Vec::new();
            let tokens = child_of_kind(node, "token_tree")?;
            generated_names(tokens, &mut names);
            let mut seen = std::collections::HashSet::new();
            names.retain(|name| seen.insert(text(*name, source)));
            let mut definition = several(SymbolKind::Generated, names, source, true)?;
            definition.name_nodes.clear();
            return Some(definition);
        }
        _ => return None,
    };
    let name = node.child_by_field_name("name")?;
    let exported = child_of_kind(node, "visibility_modifier").is_some();
    Some(Definition::named(kind, name, source)?.exported(exported))
}

/// Collects the names a macro may define: those after an item keyword, or else every name.
fn generated_names<'t>(tokens: Node<'t>, names: &mut Vec<Node<'t>>) {
    let mut every = Vec::new();
    let mut keyword = false;
    let mut cursor = tokens.walk();
    loop {
        let node = cursor.node();
        if cursor.goto_first_child() {
            continue;
        }
        let is_name = matches!(node.kind(), "identifier" | "type_identifier");
        if is_name {
            every.push(node);
            if keyword {
                names.push(node);
            }
        }
        keyword = matches!(
            node.kind(),
            "struct" | "enum" | "union" | "fn" | "static" | "const" | "type" | "trait" | "mod"
        ) || (keyword && matches!(node.kind(), "mutable_specifier" | "mut" | "ref"));
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                if names.is_empty() {
                    names.append(&mut every);
                }
                return;
            }
        }
    }
}

fn python<'t>(node: Node<'t>, outer: SymbolKind, source: &str) -> Option<Definition<'t>> {
    let public = |name: Node<'_>| !text(name, source).starts_with('_');
    match node.kind() {
        "function_definition" => {
            let name = node.child_by_field_name("name")?;
            let kind = if outer.is_type() {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            Some(Definition::named(kind, name, source)?.exported(public(name)))
        }
        "class_definition" => {
            let name = node.child_by_field_name("name")?;
            let mut definition =
                Definition::named(SymbolKind::Type, name, source)?.exported(public(name));
            definition.has_base = node.child_by_field_name("superclasses").is_some();
            Some(definition)
        }
        "assignment" if outer.is_module() || outer.is_type() => {
            let left = node.child_by_field_name("left")?;
            let mut names = Vec::new();
            match left.kind() {
                "identifier" | "pattern_list" | "tuple_pattern" => identifiers(left, &mut names),
                _ => return None,
            }
            let kind = if outer.is_type() {
                SymbolKind::Field
            } else {
                SymbolKind::Constant
            };
            several(kind, names, source, public(left))
        }
        _ => None,
    }
}

fn is_exported_script(node: Node<'_>) -> bool {
    let mut cursor = node.parent();
    while let Some(parent) = cursor {
        match parent.kind() {
            "export_statement" => return true,
            "lexical_declaration" | "variable_declaration" | "ambient_declaration" => {
                cursor = parent.parent();
            }
            _ => return false,
        }
    }
    false
}

fn is_default_export(statement: Node<'_>) -> bool {
    let mut cursor = statement.walk();
    let found = statement
        .children(&mut cursor)
        .any(|child| child.kind() == "default");
    found
}

fn script<'t>(node: Node<'t>, outer: SymbolKind, source: &str) -> Option<Definition<'t>> {
    let exported = is_exported_script(node);
    let kind = match node.kind() {
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            SymbolKind::Function
        }
        "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration" => SymbolKind::Type,
        "internal_module" | "module" if node.child_by_field_name("name").is_some() => {
            SymbolKind::Namespace
        }
        "method_definition" => SymbolKind::Method,
        "abstract_method_signature" | "method_signature" if outer.is_type() => SymbolKind::Method,
        "public_field_definition" | "field_definition" => {
            let name = node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("property"))?;
            return Definition::named(SymbolKind::Field, name, source);
        }
        "variable_declarator" if outer.is_module() => {
            let mut names = Vec::new();
            identifiers(node.child_by_field_name("name")?, &mut names);
            let callable = node.child_by_field_name("value").is_some_and(|value| {
                matches!(value.kind(), "arrow_function" | "function_expression")
            });
            let kind = if callable {
                SymbolKind::Function
            } else {
                SymbolKind::Constant
            };
            return several(kind, names, source, exported);
        }
        "export_statement"
            if is_default_export(node) && node.child_by_field_name("declaration").is_none() =>
        {
            return Some(Definition {
                kind: SymbolKind::Constant,
                name: "default".into(),
                aliases: Vec::new(),
                name_nodes: Vec::new(),
                container: None,
                implements: None,
                exported: true,
                has_base: false,
            });
        }
        _ => return None,
    };
    let default = node
        .parent()
        .is_some_and(|parent| parent.kind() == "export_statement" && is_default_export(parent));
    let mut definition =
        Definition::named(kind, node.child_by_field_name("name")?, source)?.exported(exported);
    definition.has_base = child_of_kind(node, "class_heritage").is_some();
    if default {
        definition.aliases.push("default".into());
    }
    Some(definition)
}

fn go<'t>(node: Node<'t>, outer: SymbolKind, source: &str) -> Option<Definition<'t>> {
    let public = |name: &str| name.chars().next().is_some_and(char::is_uppercase);
    let kind = match node.kind() {
        "function_declaration" => SymbolKind::Function,
        "method_declaration" => SymbolKind::Method,
        "type_spec" | "type_alias" => SymbolKind::Type,
        "const_spec" | "var_spec" if outer.is_module() => {
            let names = fields(node, "name");
            let exported = names.iter().any(|name| public(text(*name, source)));
            return several(SymbolKind::Constant, names, source, exported);
        }
        _ => return None,
    };
    let name = node.child_by_field_name("name")?;
    let mut definition =
        Definition::named(kind, name, source)?.exported(public(text(name, source)));
    if let Some(receiver) = node.child_by_field_name("receiver") {
        definition.container = Some(base_type_name(receiver, source));
        definition.has_base = true;
    }
    Some(definition)
}

fn java<'t>(node: Node<'t>, source: &str) -> Option<Definition<'t>> {
    let exported = child_of_kind(node, "modifiers")
        .is_some_and(|modifiers| text(modifiers, source).contains("public"));
    let kind = match node.kind() {
        "class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "record_declaration"
        | "annotation_type_declaration" => SymbolKind::Type,
        "method_declaration" | "constructor_declaration" => SymbolKind::Method,
        "field_declaration" | "constant_declaration" => {
            let names = fields(node, "declarator")
                .into_iter()
                .filter_map(|declarator| declarator.child_by_field_name("name"))
                .collect();
            return several(SymbolKind::Field, names, source, exported);
        }
        _ => return None,
    };
    let mut definition =
        Definition::named(kind, node.child_by_field_name("name")?, source)?.exported(exported);
    definition.has_base = node.child_by_field_name("superclass").is_some()
        || node.child_by_field_name("interfaces").is_some();
    Some(definition)
}

fn cpp_declarator<'t>(node: Node<'t>) -> Option<(Node<'t>, bool)> {
    let mut cursor = node.child_by_field_name("declarator")?;
    let mut callable = false;
    loop {
        callable |= cursor.kind() == "function_declarator";
        let next = cursor.child_by_field_name("declarator").or_else(|| {
            (cursor.kind() == "reference_declarator").then(|| cursor.named_child(0))?
        });
        match next {
            Some(next) => cursor = next,
            None => return Some((cursor, callable)),
        }
    }
}

fn cpp<'t>(node: Node<'t>, outer: SymbolKind, source: &str) -> Option<Definition<'t>> {
    let has_body = node.child_by_field_name("body").is_some();
    let kind = match node.kind() {
        "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier"
            if has_body =>
        {
            SymbolKind::Type
        }
        "namespace_definition" => SymbolKind::Namespace,
        "alias_declaration" | "concept_definition" => SymbolKind::Type,
        "preproc_def" | "preproc_function_def" => SymbolKind::Macro,
        "type_definition" => {
            let name = node.child_by_field_name("declarator")?;
            return Some(Definition::named(SymbolKind::Type, name, source)?.exported(true));
        }
        "function_definition" | "declaration" | "field_declaration"
            if outer.is_module() || outer.is_type() =>
        {
            let (mut name, callable) = cpp_declarator(node)?;
            let mut container = None;
            while name.kind() == "qualified_identifier" {
                container = name
                    .child_by_field_name("scope")
                    .map(|scope| base_type_name(scope, source));
                name = name.child_by_field_name("name")?;
            }
            let member = outer.is_type() || container.is_some();
            let kind = match (callable, member) {
                (true, true) => SymbolKind::Method,
                (true, false) => SymbolKind::Function,
                (false, true) => SymbolKind::Field,
                (false, false) => SymbolKind::Constant,
            };
            let mut definition = Definition::named(kind, name, source)?.exported(true);
            definition.container = container;
            return Some(definition);
        }
        _ => return None,
    };
    let name = node.child_by_field_name("name")?;
    let mut definition = Definition::named(kind, name, source)?.exported(true);
    definition.has_base = child_of_kind(node, "base_class_clause").is_some();
    Some(definition)
}
