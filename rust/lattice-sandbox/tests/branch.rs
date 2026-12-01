use std::fs;

use lattice_harness_api::ids::RunId;
use lattice_harness_api::tool::{BranchHandle, BranchSpec, WorkspaceBrancher};
use lattice_harness_api::HarnessError;
use lattice_sandbox::{DirBrancher, SandboxConfig};
use serde_json::Value;

fn spec(base: &std::path::Path, candidates: u32) -> BranchSpec {
    BranchSpec {
        run_id: RunId::new("run-b"),
        base_root: base.to_string_lossy().into_owned(),
        candidates,
        label: "best-of-n".to_string(),
    }
}

fn review_items(data: &std::path::Path) -> Vec<Value> {
    let body = fs::read_to_string(data.join("workspace_os.json")).expect("proposal store");
    let state: Value = serde_json::from_str(&body).expect("json");
    state["review_items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn fork_adopt_and_discard_round_trip() {
    let data = tempfile::tempdir().expect("data");
    let base = tempfile::tempdir().expect("base");
    fs::create_dir_all(base.path().join("src")).expect("mkdir");
    fs::write(base.path().join("src/lib.py"), "x = 1\n").expect("write");
    fs::write(base.path().join("old.txt"), "old\n").expect("write");
    fs::write(base.path().join("same.txt"), "same\n").expect("write");
    fs::create_dir_all(base.path().join(".git")).expect("git");
    fs::write(base.path().join(".git/HEAD"), "ref").expect("write");
    let brancher = DirBrancher::new(SandboxConfig::new(data.path()));
    let handles = brancher.fork(spec(base.path(), 2)).await.expect("fork");
    assert_eq!(handles.len(), 2);
    let worktrees = data.path().join("worktrees").canonicalize().expect("canon");
    for (n, handle) in handles.iter().enumerate() {
        assert_eq!(
            handle.path,
            worktrees
                .join("run-b")
                .join(n.to_string())
                .to_string_lossy()
        );
        assert!(std::path::Path::new(&handle.path)
            .join("src/lib.py")
            .is_file());
        assert!(!std::path::Path::new(&handle.path).join(".git").exists());
    }
    let winner = &handles[1];
    let wt = std::path::Path::new(&winner.path);
    fs::write(wt.join("src/lib.py"), "x = 2\n").expect("edit");
    fs::write(wt.join("src/new.py"), "y = 3\n").expect("add");
    fs::remove_file(wt.join("old.txt")).expect("delete");
    let report = brancher.adopt_report(winner).await.expect("adopt");
    assert_eq!(report.created, vec!["src/new.py".to_string()]);
    assert_eq!(report.unchanged, 1);
    assert_eq!(report.proposals.len(), 2);
    assert_eq!(
        fs::read_to_string(base.path().join("src/lib.py")).expect("read"),
        "x = 1\n"
    );
    assert!(
        base.path().join("old.txt").exists(),
        "deletion is only proposed"
    );
    assert_eq!(
        fs::read_to_string(base.path().join("src/new.py")).expect("read"),
        "y = 3\n"
    );
    let items = review_items(data.path());
    let kinds: Vec<&str> = items.iter().filter_map(|i| i["kind"].as_str()).collect();
    assert!(
        kinds.contains(&"file_update") && kinds.contains(&"file_delete"),
        "{items:?}"
    );
    let update = items
        .iter()
        .find(|i| i["kind"] == "file_update")
        .expect("update");
    assert_eq!(update["source"], "change_proposal");
    assert_eq!(update["payload"]["path"], "src/lib.py");
    assert_eq!(update["payload"]["new_content"], "x = 2\n");
    assert_eq!(update["status"], "pending");
    brancher.discard(handles.clone()).await.expect("discard");
    for handle in &handles {
        assert!(!std::path::Path::new(&handle.path).exists());
    }
    assert!(base.path().join("src/lib.py").exists());
}

#[tokio::test]
async fn discard_refuses_paths_outside_the_worktree_directory() {
    let data = tempfile::tempdir().expect("data");
    let base = tempfile::tempdir().expect("base");
    fs::write(base.path().join("a.txt"), "a").expect("write");
    let brancher = DirBrancher::new(SandboxConfig::new(data.path()));
    let handles = brancher.fork(spec(base.path(), 1)).await.expect("fork");
    let forged = BranchHandle {
        id: handles[0].id.clone(),
        path: base.path().to_string_lossy().into_owned(),
        base_root: handles[0].base_root.clone(),
    };
    let err = brancher.discard(vec![forged]).await.expect_err("forged");
    assert!(matches!(err, HarnessError::PolicyDenied { .. }), "{err:?}");
    assert!(base.path().join("a.txt").exists());
    let traversal = BranchHandle {
        id: "../../x/0".to_string(),
        path: handles[0].path.clone(),
        base_root: String::new(),
    };
    assert!(brancher.discard(vec![traversal]).await.is_err());
    assert!(std::path::Path::new(&handles[0].path).exists());
}

#[tokio::test]
async fn fork_does_not_follow_symlinks_out_of_the_base() {
    let data = tempfile::tempdir().expect("data");
    let base = tempfile::tempdir().expect("base");
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("secret"), "s").expect("write");
    fs::write(base.path().join("inner.txt"), "i").expect("write");
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    symlink(outside.path().join("secret"), base.path().join("escape")).expect("link");
    symlink("inner.txt", base.path().join("alias")).expect("link");
    let brancher = DirBrancher::new(SandboxConfig::new(data.path()));
    let handles = brancher.fork(spec(base.path(), 1)).await.expect("fork");
    let wt = std::path::Path::new(&handles[0].path);
    assert!(fs::symlink_metadata(wt.join("escape")).is_err());
    assert!(fs::symlink_metadata(wt.join("alias"))
        .expect("alias")
        .file_type()
        .is_symlink());
    let zero = brancher.fork(spec(base.path(), 0)).await;
    assert!(zero.is_err());
}
