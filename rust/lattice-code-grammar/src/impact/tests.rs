use super::*;

const LIB: &str = "pub fn area(side: u32) -> u32 {\n    side * side\n}\n\
    pub fn volume(side: u32) -> u32 {\n    area(side) * side\n}\n\
    pub fn label() -> &'static str {\n    \"cube\"\n}\n\
    #[cfg(test)]\nmod tests {\n    use super::*;\n\
    #[test]\n    fn volume_is_cubic() {\n        assert_eq!(volume(2), 8);\n    }\n\
    #[test]\n    fn label_is_fixed() {\n        assert_eq!(label(), \"cube\");\n    }\n}\n";

fn change(path: &str, before: Option<&str>, after: Option<&str>) -> Change {
    Change {
        old_path: before.map(|_| path.to_string()),
        new_path: after.map(|_| path.to_string()),
        before: before.map(str::to_string),
        after: after.map(str::to_string),
    }
}

fn graph(files: &[(&str, &str)]) -> CodeGraph {
    let mut graph = CodeGraph::new();
    for (path, text) in files {
        graph.upsert("r", path, text);
    }
    graph
}

fn cube(source: &str) -> CodeGraph {
    graph(&[
        ("Cargo.toml", "[package]\nname = \"cube\"\n"),
        ("src/lib.rs", source),
    ])
}

fn selected(impact: &Impact) -> Vec<&str> {
    impact
        .tests
        .iter()
        .filter_map(|test| test.name.as_deref())
        .collect()
}

#[test]
fn only_tests_that_reach_the_changed_function_are_selected() {
    let after = LIB.replace("side * side\n", "side.pow(2)\n");
    let impact = analyze(
        &cube(&after),
        "r",
        &[change("src/lib.rs", Some(LIB), Some(&after))],
    );
    assert!(!impact.must_run_all(), "{:?}", impact.uncertain);
    assert_eq!(selected(&impact), ["tests::volume_is_cubic"]);
    let volume = impact
        .public_api()
        .find(|item| item.location.qualified_name == "volume")
        .expect("the caller");
    assert_eq!((volume.distance, volume.exact), (1, true));
    assert_eq!(
        impact.plan(),
        [PlannedRun {
            runner: Runner::Cargo,
            repo: "r".into(),
            arguments: ["test", "-p", "cube", "--", "volume_is_cubic"]
                .map(String::from)
                .to_vec(),
        }]
    );
}

#[test]
fn a_git_diff_gives_the_same_answer() {
    let after = LIB.replace("side * side\n", "side.pow(2)\n");
    let diff = "diff --git a/src/lib.rs b/src/lib.rs\nindex 1..2 100644\n--- a/src/lib.rs\n\
        +++ b/src/lib.rs\n@@ -2 +2 @@\n-    side * side\n+    side.pow(2)\n";
    let impact = analyze_diff(&cube(&after), "r", diff, |_| Some(after.clone()));
    assert_eq!(
        selected(&impact.expect("a readable diff")),
        ["tests::volume_is_cubic"]
    );
}

#[test]
fn layout_and_comments_select_nothing() {
    let after = format!(
        "// a note\n{}",
        LIB.replace("area(side) * side", "area(side)\n * side")
    );
    let impact = analyze(
        &cube(&after),
        "r",
        &[change("src/lib.rs", Some(LIB), Some(&after))],
    );
    assert!(impact.tests.is_empty() && !impact.must_run_all());
}

#[test]
fn removing_a_function_affects_the_code_that_still_names_it() {
    let after = LIB.replace("pub fn label() -> &'static str {\n    \"cube\"\n}\n", "");
    let impact = analyze(
        &cube(&after),
        "r",
        &[change("src/lib.rs", Some(LIB), Some(&after))],
    );
    assert!(selected(&impact).contains(&"tests::label_is_fixed"));
}

#[test]
fn changes_beyond_the_analysis_ask_for_every_test() {
    let reasons = |impact: Impact| -> Vec<Uncertainty> {
        impact.uncertain.into_iter().map(|(why, _)| why).collect()
    };
    let graph = cube(LIB);
    let lock = change("Cargo.lock", Some("a"), Some("b"));
    assert_eq!(reasons(analyze(&graph, "r", &[lock])), [Uncertainty::Build]);
    let stale = change("src/lib.rs", Some(LIB), Some("fn other() {}"));
    assert!(reasons(analyze(&graph, "r", &[stale])).contains(&Uncertainty::StaleIndex));
    let broken = "pub fn area( {";
    let partial = change("src/lib.rs", Some(LIB), Some(broken));
    assert!(reasons(analyze(&cube(broken), "r", &[partial])).contains(&Uncertainty::SyntaxErrors));
}

#[test]
fn prose_is_ignored() {
    let impact = analyze(
        &cube(LIB),
        "r",
        &[change("README.md", Some("a"), Some("b"))],
    );
    assert!(impact.tests.is_empty() && !impact.must_run_all());
    assert_eq!(impact.ignored, ["README.md"]);
}

#[test]
fn a_trait_implementation_reaches_tests_through_the_trait() {
    let source = |answer: u8| {
        format!(
            "pub trait Ask {{ fn ask(&self) -> u8; }}\npub struct Real;\n\
             impl Ask for Real {{ fn ask(&self) -> u8 {{ {answer} }} }}\n\
             pub fn run(asker: &dyn Ask) -> u8 {{ asker.ask() }}\n\
             #[test]\nfn runs() {{ assert_eq!(run(&Real), 1); }}\n"
        )
    };
    let (before, after) = (source(2), source(1));
    let impact = analyze(
        &cube(&after),
        "r",
        &[change("src/lib.rs", Some(&before), Some(&after))],
    );
    assert_eq!(selected(&impact), ["runs"]);
}

#[test]
fn other_runners_get_their_own_arguments() {
    let files = [
        ("web/sum.ts", "export const sum = (a: number) => a + 1;\n"),
        (
            "web/sum.test.ts",
            "import { sum } from './sum';\nit('adds', () => { sum(1); });\n",
        ),
        ("py/sum.py", "def sum_all(a):\n    return a + 1\n"),
        (
            "py/test_sum.py",
            "from sum import sum_all\n\ndef test_sum():\n    assert sum_all(1) == 2\n",
        ),
    ];
    let changes = [
        change(
            files[0].0,
            Some("export const sum = (a: number) => a;\n"),
            Some(files[0].1),
        ),
        change(
            files[2].0,
            Some("def sum_all(a):\n    return a\n"),
            Some(files[2].1),
        ),
    ];
    let plan = analyze(&graph(&files), "r", &changes).plan();
    let arguments = |runner: Runner| {
        plan.iter()
            .find(|run| run.runner == runner)
            .map(|run| run.arguments.clone())
            .unwrap_or_default()
    };
    assert_eq!(arguments(Runner::Script), ["web/sum.test.ts"]);
    assert_eq!(arguments(Runner::Pytest), ["py/test_sum.py::test_sum"]);
}
