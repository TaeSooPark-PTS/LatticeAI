use super::*;

const POOL: &str = "pub struct Pool;\nimpl Pool {\n    pub fn drain(&self) {}\n}\n";
const USER: &str = "use pool::Pool;\npub fn stop(pool: &Pool) {\n    pool.drain();\n}\n";

fn workspace() -> CodeGraph {
    let mut graph = CodeGraph::new();
    let pool = "[package]\nname = \"pool\"\n";
    let user = "[package]\nname = \"user\"\n[dependencies]\npool = { path = \"../pool\" }\n";
    let stranger = "[package]\nname = \"stranger\"\n";
    for (repo, path, text) in [
        ("one", "pool/Cargo.toml", pool),
        ("one", "pool/src/lib.rs", POOL),
        ("two", "user/Cargo.toml", user),
        ("two", "user/src/lib.rs", USER),
        ("two", "stranger/Cargo.toml", stranger),
        ("two", "stranger/src/lib.rs", USER),
    ] {
        assert_eq!(graph.upsert(repo, path, text), Update::Indexed, "{path}");
    }
    graph
}

fn callers(graph: &CodeGraph, repo: &str, path: &str, line: u32) -> Vec<(String, String, bool)> {
    let id = graph.symbol_at(repo, path, line).expect("a symbol");
    graph
        .resolver()
        .callers(id)
        .into_iter()
        .filter_map(|usage| {
            let location = graph.location(usage.from)?;
            Some((location.path, location.qualified_name, usage.exact))
        })
        .collect()
}

#[test]
fn calls_cross_repositories_only_along_declared_dependencies() {
    let graph = workspace();
    assert_eq!(
        callers(&graph, "one", "pool/src/lib.rs", 3),
        [("user/src/lib.rs".to_string(), "stop".to_string(), true)]
    );
    let edges = graph.package_dependencies();
    assert_eq!(edges.len(), 1);
    assert!(edges[0].indexed && edges[0].from == "user" && edges[0].to == "pool");
}

#[test]
fn a_jump_reaches_the_definition_in_the_other_repository() {
    let graph = workspace();
    let found = graph.resolver().jump("two", "user/src/lib.rs", 3, "drain");
    assert_eq!(found.len(), 1);
    assert!(found[0].exact);
    assert_eq!(found[0].location.repo, "one");
    assert_eq!(found[0].location.start_line, 3);
}

#[test]
fn replacing_a_file_leaves_no_trace_of_the_old_one() {
    let mut graph = workspace();
    assert_eq!(
        graph.upsert("one", "pool/src/lib.rs", POOL),
        Update::Unchanged
    );
    let renamed = POOL.replace("drain", "empty");
    assert_eq!(
        graph.upsert("one", "pool/src/lib.rs", &renamed),
        Update::Indexed
    );
    assert!(graph.symbols_named("drain").is_empty());
    assert!(callers(&graph, "one", "pool/src/lib.rs", 3).is_empty());
    assert_eq!(
        graph.upsert("one", "pool/src/lib.rs", POOL),
        Update::Indexed
    );
    assert_eq!(callers(&graph, "one", "pool/src/lib.rs", 3).len(), 1);
    for (repo, path) in [
        ("one", "pool/src/lib.rs"),
        ("one", "pool/Cargo.toml"),
        ("two", "user/src/lib.rs"),
        ("two", "user/Cargo.toml"),
        ("two", "stranger/src/lib.rs"),
        ("two", "stranger/Cargo.toml"),
    ] {
        assert!(graph.remove(repo, path));
        assert!(!graph.remove(repo, path));
    }
    assert!(graph.files.is_empty() && graph.manifests.is_empty());
    assert!(graph.definitions.is_empty() && graph.references.is_empty());
    assert!(graph.importers.is_empty() && graph.assets.is_empty());
}

#[test]
fn a_value_of_unknown_type_only_reaches_types_the_function_can_hold() {
    let mut graph = CodeGraph::new();
    let source = "pub struct Turn;\nimpl Turn {\n    pub fn read(&self) {}\n}\n\
        pub struct Other;\nimpl Other {\n    pub fn read(&self) {}\n}\n\
        pub fn write() -> Turn { Turn }\n\
        pub fn check() {\n    let turn = write();\n    turn.read();\n}\n";
    graph.upsert("r", "src/lib.rs", source);
    assert_eq!(callers(&graph, "r", "src/lib.rs", 3).len(), 1);
    assert!(callers(&graph, "r", "src/lib.rs", 7).is_empty());
}

#[test]
fn a_module_with_a_path_attribute_sees_its_parent() {
    let mut graph = CodeGraph::new();
    let parent = "pub fn parse() {}\n#[cfg(test)]\n#[path = \"parse_tests.rs\"]\nmod tests;\n";
    let child = "use super::*;\n#[test]\nfn parses() { parse(); }\n";
    graph.upsert("r", "Cargo.toml", "[package]\nname = \"r\"\n");
    graph.upsert("r", "src/text/action.rs", parent);
    graph.upsert("r", "src/text/parse_tests.rs", child);
    let found = callers(&graph, "r", "src/text/action.rs", 1);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, "parses");
}

#[test]
fn imports_bind_names_in_scripts_and_python() {
    let mut graph = CodeGraph::new();
    graph.upsert("r", "web/a.ts", "export function open() {}\n");
    graph.upsert("r", "web/b.ts", "export function open() {}\n");
    let user = "import { open as start } from './a';\nexport const run = () => start();\n";
    graph.upsert("r", "web/c.ts", user);
    graph.upsert("r", "py/a.py", "def close():\n    pass\n");
    graph.upsert(
        "r",
        "py/b.py",
        "from .a import close\ndef run():\n    close()\n",
    );
    assert_eq!(callers(&graph, "r", "web/a.ts", 1).len(), 1);
    assert!(callers(&graph, "r", "web/b.ts", 1).is_empty());
    assert_eq!(callers(&graph, "r", "py/a.py", 1).len(), 1);
}
