use std::process::Command;

use super::*;

fn git(folder: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.email=a@example.com", "-c", "user.name=a"])
        .args(args)
        .current_dir(folder)
        .output()
        .expect("git");
    assert!(output.status.success(), "{args:?}: {output:?}");
}

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    std::fs::create_dir_all(target.parent().expect("parent")).expect("folder");
    std::fs::write(target, text).expect("write");
}

const AREA: &str = "pub fn area(side: u32) -> u32 {\n    side * side\n}\n";
const USER: &str = "use shapes::area;\n\npub fn volume(side: u32) -> u32 {\n    area(side) * side\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn a_cube() {\n        assert_eq!(volume(2), 8);\n    }\n\n    #[test]\n    fn nothing_to_do_with_it() {\n        assert_eq!(1 + 1, 2);\n    }\n}\n";

fn two_repositories() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::new(dir.path().join("ws")).expect("workspace");
    let root = workspace.root();
    write(root, "shapes/Cargo.toml", "[package]\nname = \"shapes\"\n");
    write(root, "shapes/src/lib.rs", AREA);
    write(
        root,
        "shapes/docs/adr.md",
        "We compute it with `area` only.\n",
    );
    write(
        root,
        "solids/Cargo.toml",
        "[package]\nname = \"solids\"\n[dependencies]\nshapes = { path = \"../shapes\" }\n",
    );
    write(root, "solids/src/lib.rs", USER);
    for repo in ["shapes", "solids"] {
        git(&root.join(repo), &["init", "-q"]);
        git(&root.join(repo), &["add", "."]);
        git(&root.join(repo), &["commit", "-q", "-m", "first"]);
    }
    (dir, workspace)
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

#[tokio::test]
async fn a_name_is_followed_into_another_repository_and_into_documents() {
    let (_dir, workspace) = two_repositories();
    let index = Arc::new(CodeIndex::default());
    let asked = args(json!({"name": "area"}));
    let found = run(&index, &workspace, "code_usages", &asked)
        .await
        .expect("usages");
    assert_eq!(found["definitions_total"], 1);
    let area = &found["definitions"][0];
    assert_eq!(
        (&area["repo"], &area["line"]),
        (&json!("shapes"), &json!(1))
    );
    assert_eq!(area["callers"]["items"][0]["repo"], "solids");
    assert_eq!(area["callers"]["items"][0]["in"], "volume");
    assert_eq!(area["documents"], json!(["shapes/docs/adr.md"]));
    assert_eq!(found["files_read"], 5);

    let again = run(&index, &workspace, "code_usages", &asked)
        .await
        .expect("usages");
    assert_eq!(again["files_read"], 0, "nothing changed");

    std::fs::remove_file(workspace.root().join("solids/src/lib.rs")).expect("remove");
    let gone = run(&index, &workspace, "code_usages", &asked)
        .await
        .expect("usages");
    assert_eq!(gone["definitions"][0]["callers"]["total"], 0);
}

#[tokio::test]
async fn a_change_selects_the_tests_that_reach_it_in_every_repository() {
    let (_dir, workspace) = two_repositories();
    let root = workspace.root();
    write(
        root,
        "shapes/src/lib.rs",
        &AREA.replace("side * side", "side.pow(2)"),
    );
    let index = Arc::new(CodeIndex::default());
    let found = run(
        &index,
        &workspace,
        "code_impact",
        &args(json!({"cwd": "shapes/src"})),
    )
    .await
    .expect("impact");
    assert_eq!(found["changed_files"], json!(["src/lib.rs"]));
    assert_eq!(found["run_every_test"], false, "{found}");
    let tests = found["tests"].to_string();
    assert!(tests.contains("a_cube"), "{tests}");
    assert!(!tests.contains("nothing_to_do_with_it"), "{tests}");
}

#[tokio::test]
async fn a_change_that_cannot_be_bounded_asks_for_every_test() {
    let (_dir, workspace) = two_repositories();
    write(
        workspace.root(),
        "shapes/build.rs",
        "fn main() { println!(\"cargo:rerun-if-changed=x\"); }\n",
    );
    let index = Arc::new(CodeIndex::default());
    let found = run(
        &index,
        &workspace,
        "code_impact",
        &args(json!({"cwd": "shapes"})),
    )
    .await
    .expect("impact");
    assert_eq!(
        found["changed_files"],
        json!(["build.rs"]),
        "a new file counts"
    );
    assert_eq!(found["run_every_test"], true);
}

#[tokio::test]
async fn a_folder_without_a_repository_and_a_missing_name_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::new(dir.path().join("ws")).expect("workspace");
    let index = Arc::new(CodeIndex::default());
    for (tool, asked) in [
        ("code_impact", json!({})),
        ("code_impact", json!({"cwd": "../.."})),
        ("code_usages", json!({"name": " "})),
    ] {
        assert!(run(&index, &workspace, tool, &args(asked)).await.is_err());
    }
}

#[test]
fn only_the_folders_asked_about_last_are_kept() {
    let index = CodeIndex::default();
    let first = index.of(Path::new("/a"));
    for folder in ["/b", "/c", "/a", "/d", "/e"] {
        index.of(Path::new(folder));
    }
    assert!(Arc::ptr_eq(&first, &index.of(Path::new("/a"))));
    assert_eq!(index.roots.lock().expect("roots").len(), MAX_ROOTS);
}
