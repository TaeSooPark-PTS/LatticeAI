use super::*;

fn facts(language: CodeLanguage, path: &str, source: &str) -> FileFacts {
    extract(language, path, source).expect("the source parses")
}

fn names(facts: &FileFacts) -> Vec<String> {
    (1u32..)
        .take(facts.symbols.len() - 1)
        .map(|index| facts.qualified_name(index))
        .collect()
}

fn has(facts: &FileFacts, name: &str, kind: SymbolKind) -> bool {
    facts
        .symbols
        .iter()
        .any(|symbol| symbol.name == name && symbol.kind == kind)
}

fn calls(facts: &FileFacts, name: &str) -> bool {
    facts
        .references
        .iter()
        .any(|reference| reference.name == name && reference.kind == ReferenceKind::Call)
}

#[test]
fn rust_items_keep_their_owner_trait_and_test_state() {
    let facts = facts(
        CodeLanguage::Rust,
        "src/lib.rs",
        r#"
pub struct Pool { size: usize }
pub trait Drain { fn drain(&self); }
impl Drain for Pool { fn drain(&self) { release(self.size); } }
impl Pool { pub fn new() -> Self { Pool { size: 0 } } }
macro_rules! pool { () => {}; }
#[cfg(test)]
mod tests {
    #[test]
    fn drains() { super::Pool::new().drain(); }
}
"#,
    );
    assert!(!facts.partial);
    let found = names(&facts);
    assert!(found.contains(&"Pool::drain".to_string()), "{found:?}");
    assert!(found.contains(&"tests::drains".to_string()), "{found:?}");
    let drain = facts
        .symbols
        .iter()
        .find(|symbol| symbol.implements.as_deref() == Some("Drain") && symbol.name == "drain")
        .expect("the trait method");
    assert_eq!(drain.container.as_deref(), Some("Pool"));
    assert!(drain.implicit && !drain.associated);
    let new = facts.symbols.iter().find(|symbol| symbol.name == "new");
    assert!(new.is_some_and(|symbol| symbol.associated && symbol.exported));
    let test = facts.symbols.iter().find(|symbol| symbol.name == "drains");
    assert!(test.is_some_and(|symbol| symbol.is_test && symbol.test_only));
    assert!(has(&facts, "pool", SymbolKind::Macro));
    assert!(calls(&facts, "release"));
}

#[test]
fn every_language_yields_definitions_and_calls() {
    let cases = [
        (
            CodeLanguage::Python,
            "a.py",
            "class Run:\n    def go(self):\n        helper()\n",
        ),
        (
            CodeLanguage::TypeScript,
            "a.ts",
            "class Run { go(): void { helper(); } }",
        ),
        (
            CodeLanguage::Tsx,
            "a.tsx",
            "class Run { go() { helper(); return <div />; } }",
        ),
        (
            CodeLanguage::JavaScript,
            "a.js",
            "class Run { go() { helper(); } }",
        ),
        (
            CodeLanguage::Go,
            "a.go",
            "package a\ntype Run struct{}\nfunc (r Run) go_() { helper() }\n",
        ),
        (
            CodeLanguage::Java,
            "Run.java",
            "class Run { void go() { helper(); } }",
        ),
        (
            CodeLanguage::Cpp,
            "a.cpp",
            "class Run { void go() { helper(); } };",
        ),
    ];
    for (language, path, source) in cases {
        let facts = facts(language, path, source);
        assert!(!facts.partial, "{path}");
        assert!(
            facts
                .symbols
                .iter()
                .any(|symbol| symbol.name == "Run" && symbol.kind.is_type()),
            "{path}"
        );
        assert!(
            facts
                .symbols
                .iter()
                .any(|symbol| symbol.name.starts_with("go")),
            "{path}"
        );
        assert!(calls(&facts, "helper"), "{path}");
    }
}

#[test]
fn a_fingerprint_ignores_layout_and_comments_but_not_tokens() {
    let print = |source: &str| {
        facts(CodeLanguage::Rust, "src/lib.rs", source)
            .symbols
            .iter()
            .find(|symbol| symbol.name == "size")
            .map(|symbol| symbol.fingerprint)
    };
    let base = print("fn size() -> u8 { 1 }");
    assert_eq!(base, print("// note\nfn size() -> u8 {\n    1\n}\n"));
    assert_ne!(base, print("fn size() -> u8 { 2 }"));
}

#[test]
fn the_type_before_a_dot_is_read_from_its_declaration() {
    let facts = facts(
        CodeLanguage::Rust,
        "src/lib.rs",
        "fn a(p: &Pool, q: u8) { p.inner.drain(); let q = other(); q.stop(); \"x\".trim(); }",
    );
    let receiver = |name: &str| {
        facts
            .references
            .iter()
            .find(|reference| reference.name == name)
            .and_then(|reference| reference.receiver.clone())
    };
    let drain = receiver("drain").expect("a declared parameter");
    assert_eq!(drain.types, ["Pool"]);
    assert_eq!(drain.fields, ["inner"]);
    assert_eq!(receiver("stop"), None);
    assert_eq!(receiver("trim").expect("a literal").types, ["str"]);
}

#[test]
fn a_method_named_like_a_primitive_is_a_call_inside_a_macro() {
    let source = "fn a(b: Body) { assert_eq!(b.str(1), 2); }";
    assert!(calls(
        &facts(CodeLanguage::Rust, "src/lib.rs", source),
        "str"
    ));
}

#[test]
fn a_return_type_is_part_of_the_signature() {
    let facts = facts(
        CodeLanguage::Rust,
        "src/lib.rs",
        "fn make() -> Pool { x() }",
    );
    let pool = facts
        .references
        .iter()
        .find(|reference| reference.name == "Pool")
        .expect("the return type");
    assert_eq!(pool.access, Access::Bare);
    assert!(pool.interface);
}

#[test]
fn sources_with_errors_are_marked() {
    assert!(facts(CodeLanguage::Rust, "src/lib.rs", "fn a( {").partial);
    let long = " ".repeat(MAX_SOURCE_BYTES + 1);
    assert_eq!(extract(CodeLanguage::Rust, "src/lib.rs", &long), None);
}
