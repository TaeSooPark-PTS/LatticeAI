//! A repository may name programs in its settings. Reading it must not start them.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use lattice_agent::tools::native_readonly::git_read;
use lattice_agent::tools::sandbox::Workspace;
use serde_json::{json, Map, Value};

fn git(folder: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(folder)
        .output()
        .expect("git");
    assert!(output.status.success(), "{args:?}: {output:?}");
}

#[tokio::test]
async fn programs_named_by_a_repository_do_not_run() {
    let folder = tempfile::tempdir().expect("folder");
    let workspace = Workspace::new(folder.path().join("ws")).expect("workspace");
    let root = workspace.root();
    let mark = folder.path().join("ran");
    let program = folder.path().join("program.sh");
    std::fs::write(&program, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).expect("write");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let program = program.to_str().expect("path");

    std::fs::write(root.join("a.txt"), "one\n").expect("write");
    std::fs::write(root.join(".gitattributes"), "*.txt diff=own\n").expect("write");
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "a@example.com"],
        &["config", "user.name", "a"],
        &["add", "."],
        &["commit", "-q", "-m", "first"],
        &["config", "diff.external", program],
        &["config", "diff.own.textconv", program],
        &["config", "core.fsmonitor", program],
    ] {
        git(root, args);
    }
    std::fs::write(root.join("a.txt"), "two\n").expect("write");

    let none = Map::new();
    for tool in ["git_status", "git_diff", "git_log", "git_show"] {
        let result = git_read::run(&workspace, tool, &none).await.expect(tool);
        assert_eq!(result["returncode"], json!(0), "{result}");
        let blocking = git_read::run_blocking(&workspace, tool, &none).expect(tool);
        assert_eq!(blocking, result);
    }
    let diff = git_read::run(&workspace, "git_diff", &none)
        .await
        .expect("diff");
    assert!(diff["stdout"]
        .as_str()
        .is_some_and(|text| text.contains("+two")));
    assert_eq!(diff["command"], Value::from("git diff --"));
    assert!(!mark.exists(), "a program of the repository ran");
}
