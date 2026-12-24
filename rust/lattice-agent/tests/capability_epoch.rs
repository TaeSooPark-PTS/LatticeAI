//! A new policy epoch ends the runs of the old one. It is alone here since it ends those of the
//! whole process.

use lattice_agent::kernel::policy::PolicyTable;
use lattice_agent::seam::worker::WorkerClient;
use lattice_agent::tools::capability::{check_external, with_pass};
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{CallScope, NativeTools, ToolConfig, ToolHost};

#[tokio::test]
async fn a_change_of_policy_ends_the_run() {
    let folder = tempfile::tempdir().expect("folder");
    let workspace = Workspace::new(folder.path().join("ws")).expect("workspace");
    let worker = WorkerClient::new("http://127.0.0.1:1");
    let tools = NativeTools::new(workspace, ToolConfig::default(), worker);
    let start = || {
        tools
            .pass(
                &CallScope::default(),
                "agent-run:1",
                &PolicyTable::default(),
            )
            .expect("issued")
            .expect("a pass")
    };
    let run = start();
    with_pass(run.clone(), async { check_external("mcp:a") })
        .await
        .expect("before");
    lattice_base::runtime::epoch::advance_policy();
    let refused = with_pass(run, async { check_external("mcp:a") }).await;
    assert!(refused
        .expect_err("after")
        .message
        .contains("started again"));
    with_pass(start(), async { check_external("mcp:a") })
        .await
        .expect("a new run");
}
