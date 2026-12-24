//! Every tool call is checked against the token of the run that makes it.

use std::time::Duration;

use lattice_agent::kernel::policy::{PolicyTable, ToolPolicy};
use lattice_agent::seam::worker::{ToolOutcome, WorkerClient};
use lattice_agent::tools::capability::{check_external, check_host, held_here, with_pass, Pass};
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{CallScope, NativeCall, NativeTools, ToolConfig, ToolHost};
use lattice_auth::capability::{Budget, Dimension, Refusal, Scope};
use lattice_auth::TrustLabel;
use serde_json::{json, Map, Value};

struct Run {
    folder: tempfile::TempDir,
    tools: NativeTools,
    policies: PolicyTable,
    scope: CallScope,
}

fn policies() -> PolicyTable {
    let mut table = PolicyTable::default();
    let command = ToolPolicy {
        risk: "exec".into(),
        ..ToolPolicy::default()
    };
    table.tools.insert("run_command".into(), command);
    table
}

impl Run {
    fn new(role: &str) -> Self {
        let folder = tempfile::tempdir().expect("folder");
        let workspace = Workspace::new(folder.path().join("ws")).expect("workspace");
        std::fs::write(workspace.root().join("a.txt"), "one").expect("write");
        let config = ToolConfig {
            brain_dir: folder.path().join("brain"),
            role: role.into(),
            ..ToolConfig::default()
        };
        let worker = WorkerClient::new("http://127.0.0.1:1");
        Self {
            tools: NativeTools::new(workspace, config.with_native_readonly(true), worker),
            policies: policies(),
            scope: CallScope {
                user_email: Some("a@example.com".into()),
                workspace_id: Some("team".into()),
            },
            folder,
        }
    }

    fn pass(&self) -> Pass {
        self.tools
            .pass(&self.scope, "agent-run:1", &self.policies)
            .expect("issued")
            .expect("a pass")
    }

    async fn call(&self, pass: &Pass, tool: &str, args: Value) -> Result<Value, String> {
        let args: Map<String, Value> = args.as_object().expect("object").clone();
        let call = NativeCall {
            tool,
            args: &args,
            policy: self.policies.get(tool),
            scope: &self.scope,
            origin: TrustLabel::UserDirect,
        };
        match with_pass(pass.clone(), self.tools.execute(call)).await {
            ToolOutcome::Result(value) => Ok(value),
            ToolOutcome::Error(error) => Err(error),
        }
    }

    fn reader(&self) -> Scope {
        let root = self.tools.workspace().root();
        let scope = Scope::default().tool("read_file").expect("tool");
        scope.read(root).expect("root").budget(Budget {
            calls: 2,
            ..Budget::default()
        })
    }
}

#[tokio::test]
async fn a_helper_may_do_less_than_its_run_and_never_more() {
    let run = Run::new("owner");
    let whole = run.pass();
    let written = json!({"path": "b.txt", "content": "two"});
    run.call(&whole, "write_file", written.clone())
        .await
        .expect("the run may write");

    let helper = whole
        .delegate("helper", run.reader(), None)
        .expect("narrower");
    let read = json!({"path": "a.txt"});
    run.call(&helper, "read_file", read.clone())
        .await
        .expect("read");
    let refused = run.call(&helper, "write_file", written).await;
    assert!(refused.expect_err("no").contains("tool_not_covered"));

    let wider = run.reader().tool("write_file").expect("tool");
    let refused = helper.delegate("other", wider, None).expect_err("wider");
    assert!(matches!(
        refused,
        Refusal::Widens(Dimension::Tool | Dimension::Delegation)
    ));

    run.call(&helper, "read_file", read.clone())
        .await
        .expect("the second call");
    let spent = run.call(&helper, "read_file", read).await;
    assert!(spent.expect_err("spent").contains("budget_spent"));
}

#[tokio::test]
async fn a_helper_ends_with_its_time_and_with_its_run() {
    let run = Run::new("owner");
    let whole = run.pass();
    let read = json!({"path": "a.txt"});
    let short = whole
        .delegate("short", run.reader(), Some(Duration::from_millis(20)))
        .expect("short");
    tokio::time::sleep(Duration::from_millis(40)).await;
    let late = run.call(&short, "read_file", read.clone()).await;
    assert!(late.expect_err("late").contains("expired"));

    let helper = whole
        .delegate("helper", run.reader(), None)
        .expect("helper");
    whole.revoke().expect("revoked");
    let after = run.call(&helper, "read_file", read).await;
    assert!(after.expect_err("after").contains("revoked"));
}

#[tokio::test]
async fn a_role_that_may_not_use_a_tool_gets_no_right_to_it() {
    let user = Run::new("user").pass().verify().expect("valid");
    let owner = Run::new("owner").pass().verify().expect("valid");
    assert!(owner.scope.tools().contains("run_command"));
    assert!(!user.scope.tools().contains("run_command"));
    assert!(user.scope.tools().contains("read_file"));
    assert_eq!(user.principal, "a@example.com");
    assert_ne!(user.capability_digest, owner.capability_digest);
}

#[tokio::test]
async fn only_a_person_reaches_every_web_page() {
    let run = Run::new("owner");
    let whole = run.pass();
    with_pass(whole.clone(), async {
        check_host("web_fetch", "example.com", 443).expect("the run browses");
        check_host("web_fetch", "example.com", 22).expect_err("another port");
        check_external("mcp:thing").expect("catalog");
    })
    .await;
    let scope = Scope::default()
        .tool("web_fetch")
        .and_then(|scope| scope.host("docs.example.com", 443))
        .expect("scope")
        .budget(Budget {
            calls: 9,
            ..Budget::default()
        });
    let helper = whole.delegate("helper", scope, None).expect("helper");
    with_pass(helper, async {
        check_host("web_fetch", "docs.example.com", 443).expect("named");
        check_host("web_fetch", "example.com", 443).expect_err("not named");
        check_external("mcp:thing").expect_err("no catalog");
    })
    .await;
    assert!(held_here().is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_out_of_the_given_folder_is_followed_before_it_is_judged() {
    let run = Run::new("owner");
    let outside = run.folder.path().join("secret.txt");
    std::fs::write(&outside, "secret").expect("write");
    let link = run.tools.workspace().root().join("link.txt");
    std::os::unix::fs::symlink(&outside, &link).expect("link");
    let scope = run.reader().tool("local_read").expect("tool");
    let helper = run.pass().delegate("helper", scope, None).expect("helper");
    let refused = run.call(&helper, "local_read", json!({"path": link})).await;
    assert!(refused.expect_err("no").contains("read_not_covered"));
}
