use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use lattice_harness_api::code::{Patch, PatchApplier, PatchSet};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::HarnessError;
use lattice_sandbox::{FsPatchApplier, SandboxConfig};

struct Fixture {
    _data: tempfile::TempDir,
    work: tempfile::TempDir,
    applier: FsPatchApplier,
}

fn fixture() -> Fixture {
    let data = tempfile::tempdir().expect("data dir");
    let work = tempfile::tempdir().expect("work dir");
    let applier = FsPatchApplier::new(&SandboxConfig::new(data.path()));
    Fixture {
        _data: data,
        work,
        applier,
    }
}

impl Fixture {
    fn root(&self) -> String {
        self.work.path().to_string_lossy().into_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.work.path().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, text).expect("write");
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.work.path().join(rel)).expect("read")
    }

    fn set(&self, patches: Vec<Patch>) -> PatchSet {
        PatchSet {
            run_id: RunId::new("run-1"),
            root: self.root(),
            description: "test".to_string(),
            patches,
        }
    }
}

fn sr(path: &str, search: &str, replace: &str, expected: u32) -> Patch {
    Patch::SearchReplace {
        path: path.to_string(),
        search: search.to_string(),
        replace: replace.to_string(),
        expected_occurrences: expected,
    }
}

#[tokio::test]
async fn search_replace_requires_exact_occurrence_count() {
    let fx = fixture();
    fx.write("a.py", "x = foo()\ny = foo()\n");
    let err = fx
        .applier
        .apply(fx.set(vec![sr("a.py", "foo()", "bar()", 1)]))
        .await
        .expect_err("two occurrences must not satisfy one");
    assert!(err.to_string().contains("occurs 2 times"), "{err}");
    assert_eq!(fx.read("a.py"), "x = foo()\ny = foo()\n");
    let outcome = fx
        .applier
        .apply(fx.set(vec![sr("a.py", "foo()", "bar()", 2)]))
        .await
        .expect("exact count applies");
    assert_eq!(outcome.files_changed, vec!["a.py".to_string()]);
    assert_eq!(fx.read("a.py"), "x = bar()\ny = bar()\n");
    let missing = fx
        .applier
        .apply(fx.set(vec![sr("a.py", "absent", "z", 1)]))
        .await
        .expect_err("zero occurrences fail");
    assert!(missing.to_string().contains("occurs 0 times"));
}

#[tokio::test]
async fn failing_patch_mid_set_leaves_every_file_untouched() {
    let fx = fixture();
    fx.write("a.txt", "alpha\n");
    fx.write("b.txt", "beta\n");
    let result = fx
        .applier
        .apply(fx.set(vec![
            sr("a.txt", "alpha", "ALPHA", 1),
            sr("b.txt", "missing", "x", 1),
        ]))
        .await;
    assert!(result.is_err());
    assert_eq!(fx.read("a.txt"), "alpha\n");
    assert_eq!(fx.read("b.txt"), "beta\n");
}

#[tokio::test]
async fn write_failure_mid_commit_rolls_back_earlier_writes() {
    let fx = fixture();
    fx.write("a.txt", "alpha\n");
    fx.write("ro/b.txt", "beta\n");
    fx.write("ro/new_parent_marker.txt", "keep\n");
    let ro = fx.work.path().join("ro");
    #[cfg(unix)]
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).expect("chmod");
    #[cfg(windows)]
    let locked = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(ro.join("b.txt"))
            .expect("lock against replacement")
    };
    let result = fx
        .applier
        .apply(fx.set(vec![
            sr("a.txt", "alpha", "ALPHA", 1),
            sr("ro/b.txt", "beta", "BETA", 1),
        ]))
        .await;
    #[cfg(unix)]
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).expect("chmod back");
    #[cfg(windows)]
    drop(locked);
    assert!(result.is_err(), "write into read-only dir must fail");
    assert_eq!(fx.read("a.txt"), "alpha\n", "earlier write restored");
    assert_eq!(fx.read("ro/b.txt"), "beta\n");
}

#[tokio::test]
async fn unified_diff_applies_exactly_and_preserves_crlf() {
    let fx = fixture();
    fx.write(
        "main.rs",
        "fn main() {\r\n    let x = 1;\r\n    println!(\"{x}\");\r\n}\r\n",
    );
    let diff = "--- a/main.rs\n+++ b/main.rs\n@@ -1,4 +1,4 @@\n fn main() {\n-    let x = 1;\n+    let x = 2;\n     println!(\"{x}\");\n }\n";
    let outcome = fx
        .applier
        .apply(fx.set(vec![Patch::UnifiedDiff {
            diff: diff.to_string(),
        }]))
        .await
        .expect("diff applies");
    assert_eq!(outcome.hunks_applied, 1);
    assert_eq!(
        fx.read("main.rs"),
        "fn main() {\r\n    let x = 2;\r\n    println!(\"{x}\");\r\n}\r\n"
    );
}

#[tokio::test]
async fn unified_diff_rejects_context_mismatch_without_fuzz() {
    let fx = fixture();
    fx.write("a.txt", "one\ntwo\nthree\n");
    let diff = "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three!\n";
    let err = fx
        .applier
        .apply(fx.set(vec![Patch::UnifiedDiff {
            diff: diff.to_string(),
        }]))
        .await
        .expect_err("context mismatch");
    assert!(err.to_string().contains("does not match"), "{err}");
    let shifted = "--- a/a.txt\n+++ b/a.txt\n@@ -2,2 +2,2 @@\n one\n-two\n+TWO\n";
    assert!(fx
        .applier
        .apply(fx.set(vec![Patch::UnifiedDiff {
            diff: shifted.to_string(),
        }]))
        .await
        .is_err());
    assert_eq!(fx.read("a.txt"), "one\ntwo\nthree\n");
}

#[tokio::test]
async fn unified_diff_handles_multiple_hunks_creation_and_no_newline() {
    let fx = fixture();
    fx.write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n");
    let diff = concat!(
        "diff --git a/a.txt b/a.txt\n",
        "--- a/a.txt\n+++ b/a.txt\n",
        "@@ -1,2 +1,2 @@\n-1\n+one\n 2\n",
        "@@ -7,2 +7,3 @@\n 7\n 8\n+9\n",
        "--- /dev/null\n+++ b/new/file.txt\n",
        "@@ -0,0 +1,2 @@\n+hello\n+world\n\\ No newline at end of file\n"
    );
    let outcome = fx
        .applier
        .apply(fx.set(vec![Patch::UnifiedDiff {
            diff: diff.to_string(),
        }]))
        .await
        .expect("applies");
    assert_eq!(outcome.hunks_applied, 3);
    assert_eq!(fx.read("a.txt"), "one\n2\n3\n4\n5\n6\n7\n8\n9\n");
    assert_eq!(fx.read("new/file.txt"), "hello\nworld");
    fx.applier
        .rollback(&outcome.snapshot)
        .await
        .expect("rollback");
    assert_eq!(fx.read("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n");
    assert!(!fx.work.path().join("new").exists(), "created dirs removed");
}

#[tokio::test]
async fn create_delete_and_rollback_round_trip() {
    let fx = fixture();
    fx.write("old.txt", "bye\n");
    let outcome = fx
        .applier
        .apply(fx.set(vec![
            Patch::CreateFile {
                path: "src/new.py".to_string(),
                content: "print('hi')\n".to_string(),
            },
            Patch::DeleteFile {
                path: "old.txt".to_string(),
            },
        ]))
        .await
        .expect("applies");
    assert_eq!(
        outcome.files_changed,
        vec!["old.txt".to_string(), "src/new.py".to_string()]
    );
    assert!(!fx.work.path().join("old.txt").exists());
    fx.applier
        .rollback(&outcome.snapshot)
        .await
        .expect("rollback");
    assert_eq!(fx.read("old.txt"), "bye\n");
    assert!(!fx.work.path().join("src").exists());
    let again = fx
        .applier
        .apply(fx.set(vec![Patch::CreateFile {
            path: "old.txt".to_string(),
            content: "x".to_string(),
        }]))
        .await;
    assert!(again.is_err(), "create refuses to overwrite");
}

#[tokio::test]
async fn binary_files_are_refused() {
    let fx = fixture();
    fs::write(fx.work.path().join("blob.bin"), [0u8, 1, 2, b'a']).expect("write");
    let err = fx
        .applier
        .apply(fx.set(vec![sr("blob.bin", "a", "b", 1)]))
        .await
        .expect_err("binary refused");
    assert!(err.to_string().contains("binary"), "{err}");
    let create = fx
        .applier
        .apply(fx.set(vec![Patch::CreateFile {
            path: "x.bin".to_string(),
            content: "a\0b".to_string(),
        }]))
        .await;
    assert!(create.is_err());
}

#[tokio::test]
async fn paths_escaping_the_workspace_are_policy_denied() {
    let fx = fixture();
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("secret.txt"), "s").expect("write");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), fx.work.path().join("link")).expect("symlink");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(outside.path(), fx.work.path().join("link"))
        .expect("symlink");
    for path in ["../escape.txt", "link/secret.txt", "/etc/hosts"] {
        let err = fx
            .applier
            .apply(fx.set(vec![sr(path, "s", "t", 1)]))
            .await
            .expect_err("escape denied");
        assert!(
            matches!(err, HarnessError::PolicyDenied { .. }),
            "{path}: {err:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(outside.path().join("secret.txt")).expect("read"),
        "s"
    );
}

#[tokio::test]
async fn explicit_snapshot_restores_later_edits() {
    let fx = fixture();
    fx.write("a.txt", "v1\n");
    let snapshot = fx
        .applier
        .snapshot(&RunId::new("run-2"), &fx.root(), vec!["a.txt".to_string()])
        .await
        .expect("snapshot");
    fx.write("a.txt", "v2\n");
    fx.applier.rollback(&snapshot).await.expect("rollback");
    assert_eq!(fx.read("a.txt"), "v1\n");
    let bogus = fx
        .applier
        .rollback(&lattice_harness_api::ids::SnapshotId::new("../etc"))
        .await;
    assert!(bogus.is_err());
    assert!(Path::new(&fx.root()).exists());
}
