use lattice_harness_api::retrieval::{SymbolKind, SymbolRef};
use lattice_ingest::chunk::ast::CodeLanguage;
use tree_sitter::{Language, Node, Parser};

const MAX_SIGNATURE_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSite {
    pub caller: Option<usize>,
    pub callee: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedFile {
    pub definitions: Vec<SymbolRef>,
    pub calls: Vec<CallSite>,
}

pub fn graph_language(path: &str) -> Option<CodeLanguage> {
    CodeLanguage::from_filename(path).filter(|language| *language != CodeLanguage::Json)
}

fn grammar(language: CodeLanguage) -> Option<Language> {
    Some(match language {
        CodeLanguage::Rust => tree_sitter_rust::LANGUAGE.into(),
        CodeLanguage::Python => tree_sitter_python::LANGUAGE.into(),
        CodeLanguage::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        CodeLanguage::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        CodeLanguage::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        CodeLanguage::Go => tree_sitter_go::LANGUAGE.into(),
        CodeLanguage::Java => tree_sitter_java::LANGUAGE.into(),
        CodeLanguage::Cpp => tree_sitter_cpp::LANGUAGE.into(),
        CodeLanguage::Json => return None,
    })
}

fn text_of<'s>(node: Node<'_>, source: &'s str) -> &'s str {
    source.get(node.start_byte()..node.end_byte()).unwrap_or("")
}

fn compact(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = joined.trim_end_matches('{').trim_end();
    trimmed.chars().take(MAX_SIGNATURE_CHARS).collect()
}

fn opens_type_scope(kind: &str) -> bool {
    matches!(
        kind,
        "impl_item"
            | "trait_item"
            | "class_definition"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "class_specifier"
            | "struct_specifier"
            | "interface_declaration"
            | "record_declaration"
            | "enum_declaration"
    )
}

fn is_function_value(node: Option<Node<'_>>) -> bool {
    node.is_some_and(|value| {
        matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "function" | "generator_function"
        )
    })
}

fn definition_kind(node: Node<'_>, in_type: bool) -> Option<SymbolKind> {
    let callable = if in_type {
        SymbolKind::Method
    } else {
        SymbolKind::Function
    };
    let has_body = node.child_by_field_name("body").is_some();
    Some(match node.kind() {
        "function_item" | "function_signature_item" | "function_definition" => callable,
        "function_declaration" | "generator_function_declaration" => SymbolKind::Function,
        "method_definition" | "method_declaration" | "constructor_declaration" => {
            SymbolKind::Method
        }
        "struct_item" | "union_item" => SymbolKind::Struct,
        "enum_item" | "enum_declaration" => SymbolKind::Enum,
        "trait_item" => SymbolKind::Trait,
        "mod_item" | "namespace_definition" | "internal_module" => SymbolKind::Module,
        "const_item" | "static_item" => SymbolKind::Constant,
        "type_item" | "type_alias_declaration" | "type_alias" => SymbolKind::TypeAlias,
        "class_definition"
        | "class_declaration"
        | "abstract_class_declaration"
        | "record_declaration" => SymbolKind::Class,
        "interface_declaration" => SymbolKind::Interface,
        "class_specifier" if has_body => SymbolKind::Class,
        "struct_specifier" if has_body => SymbolKind::Struct,
        "enum_specifier" if has_body => SymbolKind::Enum,
        "type_spec" => match node.child_by_field_name("type").map(|ty| ty.kind()) {
            Some("struct_type") => SymbolKind::Struct,
            Some("interface_type") => SymbolKind::Interface,
            _ => SymbolKind::TypeAlias,
        },
        "variable_declarator" if is_function_value(node.child_by_field_name("value")) => {
            SymbolKind::Function
        }
        _ => return None,
    })
}

fn leaf_name(node: Node<'_>, source: &str) -> String {
    match node.kind() {
        "qualified_identifier" | "scoped_identifier" => match node.child_by_field_name("name") {
            Some(name) => leaf_name(name, source),
            None => compact(text_of(node, source)),
        },
        _ => compact(text_of(node, source)),
    }
}

fn definition_name(node: Node<'_>, source: &str) -> Option<String> {
    if let Some(name) = node.child_by_field_name("name") {
        return Some(leaf_name(name, source));
    }
    let mut declarator = node.child_by_field_name("declarator")?;
    while let Some(inner) = declarator.child_by_field_name("declarator") {
        declarator = inner;
    }
    Some(leaf_name(declarator, source))
}

fn signature_start(node: Node<'_>) -> Node<'_> {
    match (node.kind(), node.parent()) {
        ("variable_declarator", Some(parent))
            if matches!(
                parent.kind(),
                "lexical_declaration" | "variable_declaration"
            ) =>
        {
            parent
        }
        ("type_spec", Some(parent)) if parent.kind() == "type_declaration" => parent,
        _ => node,
    }
}

fn signature(node: Node<'_>, source: &str) -> String {
    let start = signature_start(node);
    let body = node.child_by_field_name("body").or_else(|| {
        node.child_by_field_name("value")
            .and_then(|value| value.child_by_field_name("body"))
    });
    let raw = match body {
        Some(body) => source
            .get(start.start_byte()..body.start_byte())
            .unwrap_or(""),
        None => text_of(start, source).lines().next().unwrap_or(""),
    };
    compact(raw)
}

fn call_target(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "call_expression" | "call" => node.child_by_field_name("function"),
        "method_invocation" => node.child_by_field_name("name"),
        "new_expression" => node.child_by_field_name("constructor"),
        "object_creation_expression" => node.child_by_field_name("type"),
        _ => None,
    }
}

fn callee_name(node: Node<'_>, source: &str) -> Option<String> {
    let field = match node.kind() {
        "identifier" | "field_identifier" | "property_identifier" | "type_identifier" => {
            let name = compact(text_of(node, source));
            return (!name.is_empty()).then_some(name);
        }
        "scoped_identifier" | "qualified_identifier" | "template_function" => "name",
        "field_expression" | "selector_expression" => "field",
        "member_expression" => "property",
        "attribute" => "attribute",
        "generic_function" => "function",
        _ => return None,
    };
    callee_name(node.child_by_field_name(field)?, source)
}

struct Frame<'t> {
    node: Node<'t>,
    enclosing: Option<usize>,
    in_type: bool,
}

pub fn parse_source(path: &str, source: &str) -> Option<ParsedFile> {
    let language = grammar(graph_language(path)?)?;
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    let tree = parser.parse(source, None)?;
    let mut parsed = ParsedFile::default();
    let mut stack = vec![Frame {
        node: tree.root_node(),
        enclosing: None,
        in_type: false,
    }];
    while let Some(frame) = stack.pop() {
        let node = frame.node;
        let mut enclosing = frame.enclosing;
        let mut in_type = frame.in_type || opens_type_scope(node.kind());
        if let Some(kind) = definition_kind(node, frame.in_type) {
            if let Some(name) = definition_name(node, source).filter(|name| !name.is_empty()) {
                parsed.definitions.push(SymbolRef {
                    name,
                    kind,
                    file: path.to_string(),
                    line: u32::try_from(signature_start(node).start_position().row + 1)
                        .unwrap_or(u32::MAX),
                    signature: signature(node, source),
                });
                enclosing = Some(parsed.definitions.len() - 1);
                if matches!(kind, SymbolKind::Function | SymbolKind::Method) {
                    in_type = false;
                }
            }
        }
        if let Some(callee) = call_target(node).and_then(|target| callee_name(target, source)) {
            parsed.calls.push(CallSite {
                caller: frame.enclosing,
                callee,
            });
        }
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push(Frame {
                node: child,
                enclosing,
                in_type,
            });
        }
    }
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(parsed: &ParsedFile) -> Vec<(String, SymbolKind)> {
        parsed
            .definitions
            .iter()
            .map(|d| (d.name.clone(), d.kind))
            .collect()
    }

    #[test]
    fn rust_definitions_methods_and_calls() {
        let source = "pub struct Engine { n: u32 }\n\nimpl Engine {\n    pub fn start(&self) -> u32 {\n        helper(self.n)\n    }\n}\n\nfn helper(n: u32) -> u32 {\n    n\n}\n";
        let parsed = parse_source("src/engine.rs", source).expect("rust");
        assert_eq!(
            names(&parsed),
            vec![
                ("Engine".into(), SymbolKind::Struct),
                ("start".into(), SymbolKind::Method),
                ("helper".into(), SymbolKind::Function),
            ]
        );
        assert_eq!(
            parsed.definitions[1].signature,
            "pub fn start(&self) -> u32"
        );
        assert_eq!(parsed.definitions[1].line, 4);
        assert_eq!(parsed.definitions[0].signature, "pub struct Engine");
        assert_eq!(
            parsed.calls,
            vec![CallSite {
                caller: Some(1),
                callee: "helper".into()
            }]
        );
    }

    #[test]
    fn python_typescript_and_go_are_understood() {
        let py = parse_source(
            "app/main.py",
            "class Store:\n    def load(self):\n        return parse_rows()\n\ndef parse_rows():\n    return []\n",
        )
        .expect("python");
        assert_eq!(
            names(&py),
            vec![
                ("Store".into(), SymbolKind::Class),
                ("load".into(), SymbolKind::Method),
                ("parse_rows".into(), SymbolKind::Function),
            ]
        );
        assert_eq!(py.calls[0].callee, "parse_rows");
        let ts = parse_source(
            "web/app.ts",
            "export const render = (x: number) => { draw(x); };\ninterface Shape { area(): number }\nfunction draw(x: number) { console.log(x); }\n",
        )
        .expect("typescript");
        let ts_names = names(&ts);
        assert!(ts_names.contains(&("render".into(), SymbolKind::Function)));
        assert!(ts_names.contains(&("Shape".into(), SymbolKind::Interface)));
        assert!(ts_names.contains(&("draw".into(), SymbolKind::Function)));
        assert!(ts.calls.iter().any(|c| c.callee == "draw"));
        assert!(ts.calls.iter().any(|c| c.callee == "log"));
        let go = parse_source(
            "cmd/main.go",
            "package main\n\ntype Server struct{}\n\nfunc (s *Server) Run() { serve() }\n\nfunc serve() {}\n",
        )
        .expect("go");
        assert_eq!(
            names(&go),
            vec![
                ("Server".into(), SymbolKind::Struct),
                ("Run".into(), SymbolKind::Method),
                ("serve".into(), SymbolKind::Function),
            ]
        );
        assert_eq!(go.definitions[0].signature, "type Server struct{}");
    }

    #[test]
    fn unsupported_files_are_not_parsed() {
        assert!(parse_source("README.md", "# title").is_none());
        assert!(parse_source("data.json", "{}").is_none());
        assert!(parse_source("Main.kt", "fun main() {}").is_none());
    }
}
