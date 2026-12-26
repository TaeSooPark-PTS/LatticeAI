use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::defs::{children, definition, text, Definition};
use super::imports::{dynamic_import, imports};
use super::receivers::{field_types, Variables};
use super::{
    Access, FileFacts, Import, ImportKind, Receiver, Reference, ReferenceKind, Symbol, SymbolKind,
    MAX_SOURCE_BYTES,
};
use crate::{CodeLanguage, Node, Parser};

/// The name under which the `?` operator, which converts errors, is recorded.
pub(crate) const CONVERSION: &str = "?";

/// Cargo names the binaries of a package this way for its integration tests.
pub(crate) const BINARY_VARIABLE: &str = "CARGO_BIN_EXE_";

/// Tokens remembered to read a chain such as `self.field.method`.
const MAX_CHAIN: usize = 10;

const MAX_ASSET_CHARS: usize = 200;

/// Methods a runtime calls without a visible call site.
const IMPLICIT_METHODS: [&str; 10] = [
    "constructor",
    "toString",
    "toJSON",
    "valueOf",
    "equals",
    "hashCode",
    "compareTo",
    "iterator",
    "close",
    "render",
];

#[derive(Default)]
struct Token {
    ident: Option<String>,
    access: Option<Access>,
    text: bool,
}

struct Open {
    reference: Reference,
    turbofish: bool,
    member_only: bool,
}

struct Scope {
    depth: u32,
    symbol: u32,
    /// First byte of the function body, after which references are not part of the signature.
    body: usize,
}

type ReferenceKey = (
    u32,
    String,
    Option<String>,
    Option<Receiver>,
    ReferenceKind,
    (Access, bool),
);

struct Extractor<'s> {
    language: CodeLanguage,
    path: &'s str,
    source: &'s str,
    facts: FileFacts,
    hashers: Vec<DefaultHasher>,
    has_base: Vec<bool>,
    scopes: Vec<Scope>,
    name_nodes: HashSet<usize>,
    previous: Vec<Token>,
    variables: Vec<Variables>,
    open: Option<Open>,
    seen: HashSet<ReferenceKey>,
}

/// Parses one file. Returns `None` for formats without symbols and for oversized files.
pub fn extract(language: CodeLanguage, path: &str, source: &str) -> Option<FileFacts> {
    if language == CodeLanguage::Json || source.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let mut parser = Parser::new();
    parser.set_language(&language.language()).ok()?;
    let tree = parser.parse(source, None)?;
    let root = tree.root_node();
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
    let module = Symbol {
        name: stem.to_string(),
        aliases: Vec::new(),
        kind: SymbolKind::Module,
        parent: None,
        container: None,
        implements: None,
        start_line: 1,
        end_line: line(root.end_position().row),
        exported: true,
        is_test: super::is_test_file(language, path),
        test_only: language == CodeLanguage::Rust && in_test_target(path),
        associated: false,
        implicit: false,
        fields: Vec::new(),
        fingerprint: 0,
    };
    let mut extractor = Extractor {
        language,
        path,
        source,
        facts: FileFacts {
            language,
            symbols: vec![module],
            references: Vec::new(),
            imports: Vec::new(),
            module_files: Vec::new(),
            assets: Vec::new(),
            partial: root.has_error(),
            has_doctests: false,
        },
        hashers: vec![DefaultHasher::new()],
        has_base: vec![false],
        scopes: vec![Scope {
            depth: 0,
            symbol: 0,
            body: 0,
        }],
        name_nodes: HashSet::new(),
        previous: Vec::new(),
        variables: vec![Variables::default()],
        open: None,
        seen: HashSet::new(),
    };
    extractor.walk(root);
    Some(extractor.finish())
}

fn line(row: usize) -> u32 {
    u32::try_from(row).unwrap_or(u32::MAX - 1) + 1
}

fn is_comment(kind: &str) -> bool {
    kind.ends_with("comment")
}

/// The value of a Rust `#[path = "..."]` attribute.
fn path_attribute(attribute: &str) -> Option<&str> {
    let value = attribute.strip_prefix("#[path")?.trim_start();
    let value = value.strip_prefix('=')?.trim();
    value.strip_prefix('"')?.strip_suffix("\"]")
}

fn is_test_configuration(attribute: &str) -> bool {
    let written: String = attribute.split_whitespace().collect();
    written.starts_with("#[cfg(test)") || written.starts_with("#[cfg(all(test,")
}

/// Whether the file is built only for tests, by Cargo's layout or as a `tests` module.
fn in_test_target(path: &str) -> bool {
    if path.ends_with("/tests.rs") {
        return true;
    }
    let mut folders = path.split('/').rev().skip(1);
    folders
        .clone()
        .any(|folder| matches!(folder, "tests" | "benches"))
        && !folders.any(|folder| folder == "src")
}

fn is_test_attribute(attribute: &str) -> bool {
    let path = attribute
        .trim_start_matches(['#', '[', ' '])
        .split(['(', ']', ' ', '='])
        .next()
        .unwrap_or("");
    let name = path.rsplit("::").next().unwrap_or(path);
    name == "test" || name.starts_with("test_") || matches!(name, "rstest" | "bench")
}

impl<'s> Extractor<'s> {
    fn scope(&self) -> u32 {
        self.scopes.last().map_or(0, |scope| scope.symbol)
    }

    fn kind(&self, symbol: u32) -> SymbolKind {
        self.facts
            .symbols
            .get(symbol as usize)
            .map_or(SymbolKind::Module, |symbol| symbol.kind)
    }

    fn hash(&mut self, token: &str) {
        let scope = self.scope() as usize;
        if let Some(hasher) = self.hashers.get_mut(scope) {
            token.hash(hasher);
        }
    }

    fn walk(&mut self, root: Node<'_>) {
        let mut cursor = root.walk();
        let mut attributes: Vec<Node<'_>> = Vec::new();
        loop {
            let node = cursor.node();
            let depth = cursor.depth();
            if self.enter(node, depth, &mut attributes) && cursor.goto_first_child() {
                continue;
            }
            loop {
                if cursor.goto_next_sibling() {
                    break;
                }
                if !cursor.goto_parent() {
                    self.close_reference(None);
                    return;
                }
            }
            let depth = cursor.depth();
            while self.scopes.len() > 1
                && self.scopes.last().is_some_and(|scope| scope.depth >= depth)
            {
                self.close_reference(None);
                self.scopes.pop();
                self.variables.pop();
            }
        }
    }

    fn enter<'t>(&mut self, node: Node<'t>, depth: u32, attributes: &mut Vec<Node<'t>>) -> bool {
        let kind = node.kind();
        if is_comment(kind) {
            let comment = text(node, self.source);
            self.facts.has_doctests |= self.language == CodeLanguage::Rust
                && ["///", "//!", "/**", "/*!"]
                    .iter()
                    .any(|marker| comment.starts_with(marker))
                && comment.contains("```");
            return false;
        }
        if matches!(
            kind,
            "attribute_item" | "inner_attribute_item" | "decorator"
        ) {
            attributes.push(node);
            return false;
        }
        if let Some(found) = imports(self.language, node, self.source) {
            self.close_reference(None);
            let written = attributes.iter().map(|node| text(*node, self.source));
            let path = written.filter_map(path_attribute).next();
            if let (Some(path), Some(name)) = (path, found.first().and_then(|i| i.name.clone())) {
                self.facts.module_files.push((name, path.to_string()));
            }
            attributes.clear();
            self.record_imports(found);
            return false;
        }
        let outer = self.kind(self.scope());
        let found = definition(self.language, node, outer, self.source);
        let is_definition = found.is_some();
        if let Some(found) = found {
            self.close_reference(None);
            self.define(node, depth, found, attributes);
        }
        if !attributes.is_empty() && kind != "decorated_definition" {
            for attribute in std::mem::take(attributes) {
                self.attribute(attribute);
            }
        }
        if is_definition {
            return true;
        }
        if self.language == CodeLanguage::Rust {
            let container = self.container();
            if let Some(variables) = self.variables.last_mut() {
                variables.observe(node, container.as_deref(), self.source);
            }
        }
        if let Some(mut import) = dynamic_import(node, self.source) {
            import.from = self.scope();
            self.facts.imports.push(import);
        }
        if node.child_count() > 0 {
            return true;
        }
        self.leaf(node, false);
        false
    }

    fn record_imports(&mut self, found: Vec<Import>) {
        let scope = self.scope();
        for mut import in found {
            import.from = scope;
            let index = u32::try_from(self.facts.imports.len()).unwrap_or(u32::MAX);
            let renamed = import.reexported
                && import.kind == ImportKind::Named
                && (import.local != import.name || import.name.as_deref() == Some("default"));
            if let (true, Some(name), Some(local)) = (renamed, &import.name, &import.local) {
                let alias = self.push_symbol(Symbol {
                    name: local.clone(),
                    aliases: Vec::new(),
                    kind: SymbolKind::Alias,
                    parent: Some(scope),
                    container: None,
                    implements: None,
                    start_line: 1,
                    end_line: 1,
                    exported: true,
                    is_test: false,
                    test_only: false,
                    associated: false,
                    implicit: false,
                    fields: Vec::new(),
                    fingerprint: 0,
                });
                if let Some(hasher) = self.hashers.get_mut(alias as usize) {
                    (&import.module, name).hash(hasher);
                }
                self.facts.references.push(Reference {
                    name: name.clone(),
                    qualifier: None,
                    access: Access::Bare,
                    receiver: None,
                    interface: false,
                    kind: ReferenceKind::Call,
                    from: alias,
                    import: (!import.module.is_empty()).then_some(index),
                    line: 1,
                });
            }
            self.facts.imports.push(import);
        }
    }

    fn push_symbol(&mut self, symbol: Symbol) -> u32 {
        let index = u32::try_from(self.facts.symbols.len()).unwrap_or(u32::MAX);
        self.facts.symbols.push(symbol);
        self.hashers.push(DefaultHasher::new());
        self.has_base.push(false);
        index
    }

    fn define(
        &mut self,
        node: Node<'_>,
        depth: u32,
        found: Definition<'_>,
        attributes: &[Node<'_>],
    ) {
        let parent = self.scope();
        let owner = self.facts.symbols.get(parent as usize).cloned();
        let owner_is_type = owner.as_ref().is_some_and(|owner| owner.kind.is_type());
        let attributes: Vec<&str> = attributes
            .iter()
            .map(|attribute| text(*attribute, self.source))
            .collect();
        let is_test = self.is_test(&found, &attributes, node);
        let container = found.container.clone().or_else(|| {
            owner
                .as_ref()
                .filter(|_| owner_is_type)
                .map(|owner| owner.name.clone())
        });
        let implements = found.implements.clone().or_else(|| {
            owner
                .as_ref()
                .filter(|_| owner_is_type)
                .and_then(|owner| owner.implements.clone())
        });
        let base = self.has_base.get(parent as usize).copied() == Some(true);
        let member = found.kind == SymbolKind::Method || (found.kind.is_member() && base);
        let implicit = member
            && (base
                || implements.is_some()
                || (found.container.is_some() && found.has_base)
                || found.name.starts_with("__")
                || container.as_deref() == Some(found.name.as_str())
                || found.name.starts_with("operator")
                || found.name.starts_with('~')
                || IMPLICIT_METHODS.contains(&found.name.as_str()));
        let test_only = owner.as_ref().is_some_and(|owner| owner.test_only)
            || (self.language == CodeLanguage::Rust
                && (is_test || attributes.iter().any(|text| is_test_configuration(text))));
        let associated = self.language == CodeLanguage::Rust
            && found.kind == SymbolKind::Method
            && !node
                .child_by_field_name("parameters")
                .is_some_and(|parameters| {
                    children(parameters).iter().any(|parameter| {
                        parameter.kind() == "self_parameter"
                            || text(*parameter, self.source).starts_with("self:")
                    })
                });
        let fixture = self.language == CodeLanguage::Python
            && (is_test || attributes.iter().any(|text| text.contains("fixture")));
        let autouse = attributes.iter().any(|text| text.contains("autouse"));
        self.name_nodes
            .extend(found.name_nodes.iter().map(|node| node.id()));
        let start = node.start_position().row;
        let symbol = self.push_symbol(Symbol {
            name: found.name,
            aliases: found.aliases,
            kind: found.kind,
            parent: Some(parent),
            container,
            implements,
            start_line: line(start),
            end_line: line(node.end_position().row),
            exported: found.exported,
            is_test,
            test_only,
            associated,
            implicit,
            fields: field_types(node, self.language, self.source),
            fingerprint: 0,
        });
        if let Some(flag) = self.has_base.get_mut(symbol as usize) {
            *flag = found.has_base;
        }
        let callable = matches!(found.kind, SymbolKind::Function | SymbolKind::Method);
        let body = match node.child_by_field_name("body") {
            Some(body) if callable => body.start_byte(),
            _ if callable && self.language == CodeLanguage::Rust => usize::MAX,
            _ if callable => node.start_byte(),
            _ => usize::MAX,
        };
        self.scopes.push(Scope {
            depth,
            symbol,
            body,
        });
        let variables = self.variables.last().map(Variables::nested);
        self.variables.push(variables.unwrap_or_default());
        if fixture {
            self.fixture_parameters(node);
        }
        if autouse {
            let name = self.facts.symbols[symbol as usize].name.clone();
            self.push_reference(Reference {
                name,
                qualifier: None,
                access: Access::Bare,
                receiver: None,
                interface: false,
                kind: ReferenceKind::Call,
                from: 0,
                import: None,
                line: line(start),
            });
        }
    }

    fn is_test(&self, found: &Definition<'_>, attributes: &[&str], node: Node<'_>) -> bool {
        if !matches!(found.kind, SymbolKind::Function | SymbolKind::Method) {
            return false;
        }
        let file = self.path.rsplit('/').next().unwrap_or(self.path);
        match self.language {
            CodeLanguage::Rust => attributes.iter().any(|text| is_test_attribute(text)),
            CodeLanguage::Python => {
                found.name.starts_with("test")
                    && (file.starts_with("test") || file.ends_with("_test.py"))
            }
            CodeLanguage::Go => {
                file.ends_with("_test.go")
                    && ["Test", "Benchmark", "Fuzz", "Example"]
                        .iter()
                        .any(|prefix| found.name.starts_with(prefix))
            }
            CodeLanguage::Java => children(node)
                .into_iter()
                .filter(|child| child.kind() == "modifiers")
                .flat_map(children)
                .any(|annotation| {
                    let name = text(annotation, self.source);
                    let name = name.split('(').next().unwrap_or("");
                    name.starts_with('@') && name.ends_with("Test")
                }),
            _ => false,
        }
    }

    fn fixture_parameters(&mut self, node: Node<'_>) {
        let Some(parameters) = node.child_by_field_name("parameters") else {
            return;
        };
        let from = self.scope();
        for parameter in children(parameters) {
            let name = match parameter.kind() {
                "identifier" => parameter,
                _ => match parameter.named_child(0) {
                    Some(name) if name.kind() == "identifier" => name,
                    _ => continue,
                },
            };
            self.push_reference(Reference {
                name: text(name, self.source).to_string(),
                qualifier: None,
                access: Access::Bare,
                receiver: None,
                interface: false,
                kind: ReferenceKind::Call,
                from,
                import: None,
                line: line(name.start_position().row),
            });
        }
    }

    fn attribute(&mut self, attribute: Node<'_>) {
        let mut cursor = attribute.walk();
        loop {
            let node = cursor.node();
            if cursor.goto_first_child() {
                continue;
            }
            self.leaf(node, true);
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    self.close_reference(None);
                    return;
                }
            }
        }
    }

    fn leaf(&mut self, node: Node<'_>, attribute: bool) {
        let kind = node.kind();
        let token = text(node, self.source);
        if token.is_empty() {
            return;
        }
        self.hash(token);
        self.close_reference(Some(token));
        let access = match token {
            "::" => Some(Access::Path),
            "." | "?." => Some(Access::Dot),
            "->" if self.language == CodeLanguage::Cpp => Some(Access::Dot),
            _ => None,
        };
        let mut ident = None;
        // WHY: inside a macro call the grammar reads a method named like a primitive as a type.
        let named = (kind.ends_with("identifier") && kind != "statement_identifier")
            || (kind == "primitive_type" && self.follows_dot());
        if named {
            ident = Some(token.to_string());
            if !self.name_nodes.contains(&node.id()) {
                self.open_reference(node, token);
            }
        } else if matches!(token, "self" | "Self" | "this" | "super" | "crate" | "cls") {
            ident = Some(token.to_string());
        } else if token == "?" && self.language == CodeLanguage::Rust {
            self.push_reference(Reference {
                name: CONVERSION.into(),
                qualifier: None,
                access: Access::Dot,
                receiver: None,
                interface: false,
                kind: ReferenceKind::Call,
                from: self.scope(),
                import: None,
                line: line(node.start_position().row),
            });
        } else if kind.contains("string") {
            self.literal(token, attribute, line(node.start_position().row));
        }
        if self.previous.len() == MAX_CHAIN {
            self.previous.remove(0);
        }
        self.previous.push(Token {
            ident,
            access,
            text: kind.contains("string") || token.ends_with('"'),
        });
    }

    fn open_reference(&mut self, node: Node<'_>, token: &str) {
        let separator = self.previous.last().and_then(|token| token.access);
        let access = separator.unwrap_or(Access::Bare);
        let owner = self.previous.iter().rev().nth(1);
        let qualifier = separator
            .and(owner)
            .and_then(|owner| owner.ident.clone())
            .filter(|owner| {
                access != Access::Path
                    || !self
                        .variables
                        .last()
                        .is_some_and(|variables| variables.is_generic(owner))
            });
        let receiver = (access == Access::Dot && self.language == CodeLanguage::Rust)
            .then(|| self.receiver())
            .flatten();
        let interface = self
            .scopes
            .last()
            .is_some_and(|scope| node.start_byte() < scope.body);
        let member_only = access == Access::Bare
            && matches!(node.kind(), "property_identifier" | "field_identifier");
        self.open = Some(Open {
            reference: Reference {
                name: token.to_string(),
                qualifier,
                access,
                receiver,
                interface,
                kind: ReferenceKind::Mention,
                from: self.scope(),
                import: None,
                line: line(node.start_position().row),
            },
            turbofish: false,
            member_only,
        });
    }

    fn follows_dot(&self) -> bool {
        let last = self.previous.last().and_then(|token| token.access);
        last == Some(Access::Dot)
    }

    /// Reads the declared type of the value a chain of field accesses starts from.
    fn receiver(&self) -> Option<Receiver> {
        let mut tokens = self.previous.iter().rev().skip(1);
        let mut fields = Vec::new();
        loop {
            let token = tokens.next()?;
            if token.text && fields.is_empty() {
                return Some(Receiver {
                    types: vec!["str".into()],
                    fields,
                });
            }
            let name = token.ident.as_deref()?;
            match tokens.next().and_then(|token| token.access) {
                Some(Access::Dot) => fields.push(name.to_string()),
                Some(_) => return None,
                None => {
                    fields.reverse();
                    let types = if name == "self" {
                        vec![self.container()?]
                    } else {
                        self.variables.last()?.types(name)?
                    };
                    return Some(Receiver { types, fields });
                }
            }
        }
    }

    fn container(&self) -> Option<String> {
        self.scopes.iter().rev().find_map(|scope| {
            let symbol = self.facts.symbols.get(scope.symbol as usize)?;
            symbol.container.clone()
        })
    }

    /// Settles the kind of the last reference from the token that follows it.
    fn close_reference(&mut self, next: Option<&str>) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        match next {
            Some("(") => open.reference.kind = ReferenceKind::Call,
            Some("!") if self.language == CodeLanguage::Rust => {
                open.reference.kind = ReferenceKind::Macro;
            }
            Some("::") if self.language == CodeLanguage::Rust && !open.turbofish => {
                open.turbofish = true;
                self.open = Some(open);
                return;
            }
            Some("<") if open.turbofish => open.reference.kind = ReferenceKind::Call,
            _ if open.member_only => return,
            _ if open.reference.access == Access::Bare
                && self
                    .variables
                    .last()
                    .is_some_and(|variables| variables.is_bound(&open.reference.name)) =>
            {
                return;
            }
            _ => {}
        }
        self.push_reference(open.reference);
    }

    fn push_reference(&mut self, reference: Reference) {
        let key = (
            reference.from,
            reference.name.clone(),
            reference.qualifier.clone(),
            reference.receiver.clone(),
            reference.kind,
            (reference.access, reference.interface),
        );
        if self.seen.insert(key) {
            self.facts.references.push(reference);
        }
    }

    fn literal(&mut self, token: &str, attribute: bool, line: u32) {
        let value = token.trim_matches(['"', '\'', '`']);
        if value.is_empty() || value.len() > MAX_ASSET_CHARS || value.contains(['\n', ' ']) {
            return;
        }
        let from = self.scope();
        let file = value.rsplit(['/', '\\']).next().unwrap_or(value);
        if (file.contains('.') && !file.starts_with('.')) || file.starts_with(BINARY_VARIABLE) {
            self.facts.assets.push((value.to_string(), from));
        }
        if !attribute {
            return;
        }
        let mut path = value.rsplit("::");
        let Some(name) = path.next() else {
            return;
        };
        let qualifier = path.next().map(str::to_string);
        let mut targets = vec![(name, qualifier)];
        for generated in ["serialize", "deserialize"] {
            targets.push((generated, Some(name.to_string())));
        }
        for (name, qualifier) in targets {
            self.push_reference(Reference {
                name: name.to_string(),
                access: if qualifier.is_some() {
                    Access::Path
                } else {
                    Access::Bare
                },
                qualifier,
                receiver: None,
                interface: false,
                kind: ReferenceKind::Call,
                from,
                import: None,
                line,
            });
        }
    }

    fn finish(mut self) -> FileFacts {
        for (symbol, hasher) in self.facts.symbols.iter_mut().zip(&self.hashers) {
            symbol.fingerprint = hasher.finish();
        }
        let mut locals: HashMap<&str, Vec<u32>> = HashMap::new();
        for (index, import) in self.facts.imports.iter().enumerate() {
            let exported_only = import.reexported
                && !matches!(self.language, CodeLanguage::Rust | CodeLanguage::Python);
            if let (Some(local), false, Ok(index)) =
                (&import.local, exported_only, u32::try_from(index))
            {
                locals.entry(local).or_default().push(index);
            }
        }
        let mut references = Vec::with_capacity(self.facts.references.len());
        for reference in std::mem::take(&mut self.facts.references) {
            let bare = reference.access == Access::Bare;
            let local = if bare {
                Some(reference.name.as_str())
            } else {
                reference.qualifier.as_deref()
            };
            let found = local
                .filter(|_| reference.import.is_none())
                .and_then(|local| locals.get(local));
            let Some(found) = found else {
                references.push(reference);
                continue;
            };
            for index in found {
                let original = self
                    .facts
                    .imports
                    .get(*index as usize)
                    .and_then(|import| import.name.clone());
                let mut linked = reference.clone();
                linked.import = Some(*index);
                match original {
                    Some(name) if bare => linked.name = name,
                    Some(name) if name != "default" => linked.qualifier = Some(name),
                    _ => {}
                }
                references.push(linked);
            }
        }
        self.facts.references = references;
        self.facts
    }
}
