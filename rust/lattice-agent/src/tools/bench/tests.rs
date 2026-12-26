use lattice_harness_api::sandbox::SandboxIsolation;
use lattice_harness_api::{BoxFuture, HarnessResult};

use super::*;
use crate::tools::sandbox::Workspace;

/// A sandbox that holds nothing back.
struct Unlocked;

impl SandboxExecutor for Unlocked {
    fn isolation(&self, _: &SandboxProfile) -> SandboxIsolation {
        SandboxIsolation::default()
    }

    fn execute<'a>(&'a self, _: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        panic!("code ran outside a sandbox")
    }
}

#[tokio::test]
async fn without_an_enforced_sandbox_nothing_runs() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path().join("work")).unwrap();
    let root = workspace.root();
    std::fs::write(
        root.join("package.json"),
        "{\"scripts\":{\"test\":\"true\"}}",
    )
    .unwrap();
    let bench = CodeBench::new(Arc::new(Unlocked), dir.path().join("bench"));
    if programs::node(root).is_some() {
        let test = "import test from 'node:test';\ntest('a', () => {});\n";
        let refused = bench.prove(&workspace, "price.test.js", test).await;
        assert!(refused.unwrap_err().message.contains("filesystem"));
    }
    if programs::npm(root).is_some() {
        let refused = bench
            .build(root, root, "test", Duration::from_secs(5))
            .await;
        assert!(refused.unwrap_err().message.contains("filesystem"));
    }
}
