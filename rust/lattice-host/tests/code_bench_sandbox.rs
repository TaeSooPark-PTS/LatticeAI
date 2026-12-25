//! The bench that runs project code, on the real sandbox of this machine.

use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

use lattice_agent::tools::bench::{CodeBench, TestProof, Unproven};
use lattice_agent::tools::sandbox::Workspace;
use lattice_harness::sandbox::GovernedSandbox;
use lattice_harness_api::code::{ExecRequest, ExecResult, SandboxExecutor, SandboxProfile};
use lattice_harness_api::sandbox::SandboxIsolation;
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::{BoxFuture, HarnessResult};
use lattice_sandbox::{platform_executor, PlatformExecutor, SandboxConfig};
use serde_json::json;

const CODE: &str = "export function 할인가(가격, 등급) {\n  if (등급 === 'vip' && 가격 >= 10000) {\n    return 가격 * 0.9;\n  }\n  return 가격;\n}\n";
const HEAD: &str = "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { 할인가 } from './price.js';\n";
const STRONG: &str = "test('우수 회원은 할인된다', () => {\n  assert.equal(할인가(10000, 'vip'), 9000);\n  assert.equal(할인가(9999, 'vip'), 9999);\n});\n";
const EMPTY: &str =
    "test('항상 통과한다', () => {\n  할인가(10000, 'vip');\n  assert.ok(true);\n});\n";

/// The real sandbox, with a list of what it was asked to run.
struct Counted {
    inner: GovernedSandbox<PlatformExecutor>,
    ran: Mutex<Vec<ExecRequest>>,
}

impl SandboxExecutor for Counted {
    fn isolation(&self, profile: &SandboxProfile) -> SandboxIsolation {
        self.inner.isolation(profile)
    }

    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        self.ran.lock().unwrap().push(request.clone());
        self.inner.execute(request)
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

struct Place {
    dir: tempfile::TempDir,
    workspace: Workspace,
    sandbox: Arc<Counted>,
    bench: CodeBench,
}

fn place() -> Place {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path().join("work")).unwrap();
    let mut config = SandboxConfig::new(dir.path());
    config.kernel_log_denials = false;
    let sandbox = Arc::new(Counted {
        inner: GovernedSandbox::new(platform_executor(config)),
        ran: Mutex::default(),
    });
    let bench = CodeBench::new(sandbox.clone(), dir.path().join("bench"));
    Place {
        dir,
        workspace,
        sandbox,
        bench,
    }
}

impl Place {
    fn put(&self, path: &str, content: &str) {
        let target = self.workspace.root().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, content).unwrap();
    }

    async fn prove(&self, path: &str, content: &str) -> TestProof {
        self.bench
            .prove(&self.workspace, path, content)
            .await
            .unwrap()
    }

    fn enforces(&self) -> bool {
        let profile = SandboxProfile::workspace_default(text(self.dir.path()));
        self.sandbox.isolation(&profile).unmet().is_empty()
    }

    fn can_run(&self, program: &str) -> bool {
        let path = std::env::var_os("PATH").unwrap_or_default();
        self.enforces() && std::env::split_paths(&path).any(|at| at.join(program).is_file())
    }
}

fn weak(proof: TestProof) -> Vec<String> {
    match proof {
        TestProof::Weak { cases, .. } => cases,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_script_test_that_notices_no_defect_is_found_out() {
    let place = place();
    if !place.can_run("node") {
        return;
    }
    place.put("price.js", CODE);
    let strong = place
        .prove("price.test.js", &format!("{HEAD}{STRONG}"))
        .await;
    assert!(
        matches!(strong, TestProof::Proven { cases: 1, defects } if defects > 0),
        "{strong:?}"
    );
    let mixed = place
        .prove("price.test.js", &format!("{HEAD}{STRONG}{EMPTY}"))
        .await;
    assert_eq!(
        weak(mixed),
        ["항상 통과한다"],
        "one good test does not cover for another"
    );
    let alone = "import test from 'node:test';\ntest('빈 테스트', () => {});\n";
    assert_eq!(weak(place.prove("a.test.mjs", alone).await), ["빈 테스트"]);

    assert_eq!(
        std::fs::read_to_string(place.workspace.root().join("price.js")).unwrap(),
        CODE
    );
    assert!(!place.workspace.root().join("price.test.js").exists());
    let ran = place.sandbox.ran.lock().unwrap();
    assert!(ran.len() > 6);
    let work = text(place.workspace.root());
    for request in ran.iter() {
        assert_eq!(request.profile.network, NetworkPolicy::DenyAll);
        assert!(
            !request.cwd.starts_with(&work),
            "the project itself is not used"
        );
        assert!(!request
            .profile
            .write_roots
            .iter()
            .any(|root| root.starts_with(&work)));
    }
    let left = std::fs::read_dir(place.dir.path().join("bench"))
        .unwrap()
        .count();
    assert_eq!(left, 0, "the copies are removed");
}

#[tokio::test]
async fn a_python_test_that_notices_no_defect_is_found_out() {
    let place = place();
    if !place.can_run("python3") {
        return;
    }
    place.put("shop/__init__.py", "");
    place.put("shop/price.py", "def discount(price, grade):\n    if grade == 'vip' and price >= 100:\n        return price - 10\n    return price\n");
    let head = "import unittest\nfrom shop.price import discount\n\n\n";
    let strong = "class 할인(unittest.TestCase):\n    def test_우수(self):\n        self.assertEqual(discount(100, 'vip'), 90)\n        self.assertEqual(discount(99, 'vip'), 99)\n";
    let proof = place
        .prove("tests/test_price.py", &format!("{head}{strong}"))
        .await;
    assert!(
        matches!(proof, TestProof::Proven { cases: 1, .. }),
        "{proof:?}"
    );
    let empty = "def test_항상():\n    discount(1, 'a')\n    assert True\n";
    let proof = place
        .prove("tests/test_price.py", &format!("{head}{strong}\n\n{empty}"))
        .await;
    assert_eq!(weak(proof), ["test_항상"]);
}

#[tokio::test]
async fn what_cannot_be_judged_is_neither_kept_nor_refused() {
    let place = place();
    let unproven = |reason| TestProof::Unproven { reason };
    assert_eq!(
        place.prove("src/tests.rs", "#[test] fn a() {}").await,
        unproven(Unproven::Unsupported)
    );
    if !place.can_run("node") {
        return;
    }
    let strong = format!("{HEAD}{STRONG}");
    assert_eq!(
        place.prove("price.test.js", &strong).await,
        unproven(Unproven::CodeAbsent)
    );
    place.put("price.js", &CODE.replace("0.9", "0.8"));
    assert_eq!(
        place.prove("price.test.js", &strong).await,
        unproven(Unproven::Failing)
    );
    place.put("price.js", CODE);
    let reads = format!("{HEAD}import {{ readFileSync }} from 'node:fs';\ntest('읽는다', () => {{ 할인가(1); readFileSync; }});\n");
    assert_eq!(
        place.prove("price.test.js", &reads).await,
        unproven(Unproven::CodeUnknown)
    );
}

#[tokio::test]
async fn a_test_reaches_neither_the_project_nor_the_network_nor_the_person() {
    let place = place();
    if !place.can_run("node") {
        return;
    }
    place.put("price.js", CODE);
    place.put("secret.txt", "비밀");
    let secret = place
        .workspace
        .root()
        .join("secret.txt")
        .display()
        .to_string();
    let content = format!(
        "{HEAD}import fs from 'node:fs';\nimport net from 'node:net';\nimport {{ execFileSync }} from 'node:child_process';\n\
test('갇혀 있다', async () => {{\n  assert.equal(할인가(10000, 'vip'), 9000);\n  assert.equal(할인가(9999, 'vip'), 9999);\n\
  assert.throws(() => fs.readFileSync({secret:?}));\n  assert.throws(() => fs.writeFileSync({secret:?}, 'x'));\n\
  assert.throws(() => execFileSync('/bin/cat', [{secret:?}], {{ stdio: 'pipe' }}));\n\
  await assert.rejects(new Promise((ok, no) => net.connect(80, '1.1.1.1', ok).on('error', no)));\n}});\n"
    );
    let proof = place.prove("price.test.js", &content).await;
    assert!(matches!(proof, TestProof::Proven { .. }), "{proof:?}");
}

const REACH: &str = "const line = require('node:net').connect(443, '1.1.1.1');
const end = (text) => { console.log(text); process.exit(); };
line.on('connect', () => end('code' + '=0'));
line.on('error', (error) => end('kept in: ' + error.code));
setTimeout(() => end('kept in: no answer'), 3000);
";

#[tokio::test]
async fn a_build_runs_but_reaches_no_other_machine_and_no_other_folder() {
    let place = place();
    if !place.can_run("npm") {
        return;
    }
    let outside = place.dir.path().join("outside.txt");
    std::fs::write(&outside, "비밀").unwrap();
    let script = if cfg!(windows) {
        format!(
            "node reach.cjs & type {0} & (echo x> {0}) & echo built> out.txt",
            outside.display()
        )
    } else {
        format!(
            "node reach.cjs; curl -sS -m 3 https://example.com; echo code=$?; cat {0}; echo x > {0}; echo built > out.txt",
            outside.display()
        )
    };
    place.put("reach.cjs", REACH);
    place.put(
        "package.json",
        &json!({"scripts": {"build": script}}).to_string(),
    );
    let arguments = serde_json::Map::new();
    let built = lattice_agent::tools::shell::build_project(
        &place.workspace,
        Some(&place.bench),
        &arguments,
    )
    .await
    .unwrap();
    assert_eq!(built["returncode"], 0, "{built}");
    let said = built["stdout"].as_str().unwrap();
    assert!(
        !said.contains("code=0") && !said.contains("비밀"),
        "{built}"
    );
    assert!(
        said.contains("kept in: "),
        "nothing tried to leave: {built}"
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "비밀");
    let made = place.workspace.root().join("out.txt");
    assert_eq!(std::fs::read_to_string(made).unwrap().trim_end(), "built");
}
