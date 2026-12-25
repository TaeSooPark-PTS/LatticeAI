//! A run that fails, is left or dies with the application leaves no damaged file behind, and a
//! finished run can be taken back. Everything goes through the front door of the product.

#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/turns.rs"]
mod turns;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::Method;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use lattice_agent::tools::sandbox::{resolve_isolated_agent_root, IsolatedRootSpec};
use lattice_host::gateway::agent_bind::{bind_agent_run, AgentBindState};
use lattice_host::gateway::product::product_router;
use serde_json::{json, Value};

use product_controls::{product, product_with_worker, request};

const EMAILS: &[&str] = &["owner@lattice.test", "other@lattice.test"];
const REPORT: &str = "보고서_9월.txt";
const SUMMARY: &str = "보관함/9월/요약.md";
const ORIGINAL: &str = "9월 매출은 지난달과 같습니다.\n";
const ASKED: &str = "보고서_9월.txt를 고치고 요약을 보관함에 저장해줘";

type Reply = Arc<dyn Fn(usize) -> Option<Value> + Send + Sync>;

/// A model that answers its n-th question with `reply(n)`. `None` never answers.
async fn model(reply: Reply) -> (String, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    let app = Router::new().route(
        "/agent/llm",
        post(move |_: Json<Value>| {
            let answer = reply(counter.fetch_add(1, Ordering::SeqCst));
            async move {
                match answer {
                    Some(Value::Null) => axum::http::StatusCode::BAD_GATEWAY.into_response(),
                    Some(text) => Json(json!({"text": text.to_string()})).into_response(),
                    None => std::future::pending().await,
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}"), asked)
}

struct App {
    dir: PathBuf,
    router: Router,
    tokens: Vec<String>,
    asked: Arc<AtomicUsize>,
}

impl App {
    async fn open(dir: &Path, reply: Reply) -> Self {
        let (origin, asked) = model(reply).await;
        let (state, tokens) = product_with_worker(dir, EMAILS, &origin);
        let bind = AgentBindState::from_product(&state);
        Self {
            dir: dir.to_path_buf(),
            router: product_router(&state)
                .layer(axum::middleware::from_fn_with_state(bind, bind_agent_run)),
            tokens,
            asked,
        }
    }

    async fn call(&self, who: usize, method: Method, path: &str, body: Value) -> (u16, Value) {
        let (status, _, value) =
            request(&self.router, method, path, &self.tokens[who], None, body).await;
        (status.as_u16(), value)
    }

    async fn ask(&self) -> (u16, Value) {
        let body = json!({"message": ASKED, "language_hint": "Korean", "max_steps": 50,
            "permission_mode": "trusted", "agent_profile": "standard", "probe_profile": false});
        let (status, first) = self.call(0, Method::POST, "/agent", body).await;
        let Some(token) = first["approval"]["token"].as_str() else {
            return (status, first);
        };
        let body = json!({"run_id": first["run_id"], "approval_token": token, "approved": true});
        self.call(0, Method::POST, "/agent/resume", body).await
    }

    async fn runs(&self, who: usize) -> Vec<Value> {
        let path = "/api/agent/changes";
        let (status, value) = self.call(who, Method::GET, path, json!({})).await;
        assert_eq!(status, 200, "{value}");
        value["runs"].as_array().unwrap().clone()
    }

    async fn decide(&self, who: usize, run: &Value, verb: &str) -> (u16, Value) {
        let path = format!(
            "/api/agent/changes/{}/{verb}",
            run["run_id"].as_str().unwrap()
        );
        self.call(who, Method::POST, &path, json!({})).await
    }

    async fn reviews(&self) -> Vec<Value> {
        let path = "/automation/reviews?source=agent_followup";
        let (_, value) = self.call(0, Method::GET, path, json!({})).await;
        value["items"].as_array().unwrap().clone()
    }

    fn root(&self) -> PathBuf {
        root(&self.dir)
    }
}

fn root(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir.join("agent")).unwrap();
    let root = resolve_isolated_agent_root(&IsolatedRootSpec {
        base_root: dir.join("agent"),
        user_id: Some(EMAILS[0].into()),
        tenant_id: None,
        workspace_id: None,
        shared_authorized: false,
        require_user_isolation: true,
    })
    .unwrap();
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn seed(dir: &Path) -> PathBuf {
    let root = root(dir);
    std::fs::write(root.join(REPORT), ORIGINAL).unwrap();
    root
}

fn write(path: &str, content: &str) -> Value {
    json!({"action": "write_file", "args": {"path": path, "content": content}})
}

fn plan() -> Value {
    json!({"action": "plan", "goal": "보고서 고치기", "steps": [
        {"action": "write_file", "args": {"path": REPORT}},
        {"action": "write_file", "args": {"path": SUMMARY}}]})
}

fn new_report() -> String {
    "9월 매출은 지난달보다 12% 늘었습니다.\n".into()
}

/// Plans, writes both files twice over the report, and then says `last`.
fn script(last: &'static [Value]) -> Reply {
    Arc::new(move |turn| {
        Some(match turn {
            0 => plan(),
            1 => write(REPORT, "9월 매출은 늘었습니다.\n"),
            2 => write(REPORT, &new_report()),
            3 => write(SUMMARY, "# 요약\n\n매출이 12% 늘었습니다.\n"),
            4 => json!({"action": "final", "message": "보고서를 고치고 요약을 저장했습니다."}),
            later => return last.get(later - 5).cloned(),
        })
    })
}

fn leak(values: Vec<Value>) -> &'static [Value] {
    Box::leak(values.into_boxed_slice())
}

fn verdict(verdict: &str, next: &str) -> Value {
    json!({"action": "verdict", "verdict": verdict, "next_state": next,
        "reason": "확인했습니다", "corrections": []})
}

fn untouched(root: &Path) {
    assert_eq!(
        std::fs::read_to_string(root.join(REPORT)).unwrap(),
        ORIGINAL
    );
    assert!(!root.join("보관함").exists(), "a new folder stayed behind");
}

#[tokio::test]
async fn a_failed_run_puts_every_file_back_and_says_so() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path(), script(leak(vec![verdict("FAIL", "ROLLBACK")]))).await;
    let root = seed(dir.path());
    let (status, done) = app.ask().await;
    assert_eq!(
        (status, &done["final_state"]),
        (200, &json!("FAILED")),
        "{done}"
    );
    untouched(&root);
    let said = done["response"].as_str().unwrap();
    assert!(
        said.contains("파일 2개를 실행 전으로 되돌렸습니다"),
        "{said}"
    );
    assert_eq!(done["created_files"], json!([]));
    let runs = app.runs(0).await;
    assert_eq!(runs[0]["state"], "restored");
    assert_eq!(runs[0]["reason"], "failed");
    assert_eq!(runs[0]["request"], ASKED);
    assert!(app.runs(1).await.is_empty(), "nobody else sees it");
    assert!(app.reviews().await.is_empty(), "nothing is left to decide");
}

#[tokio::test]
async fn a_model_that_goes_away_does_not_leave_half_a_job() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path(), script(leak(vec![Value::Null; 50]))).await;
    let root = seed(dir.path());
    let (status, answer) = app.ask().await;
    assert_eq!(status, 502, "{answer}");
    let told = answer["detail"].as_str().unwrap();
    assert!(told.contains("실행 전으로 되돌렸습니다"), "{told}");
    untouched(&root);
}

#[tokio::test]
async fn a_caller_who_leaves_stops_the_run_and_its_changes_go() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path(), script(&[])).await;
    let root = seed(dir.path());
    {
        let asking = app.ask();
        tokio::pin!(asking);
        while app.asked.load(Ordering::SeqCst) < 6 {
            tokio::select! {
                answer = &mut asking => panic!("the model never answered: {answer:?}"),
                () = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
        assert!(root.join(SUMMARY).exists());
    }
    let started = Instant::now();
    while app.runs(0).await.is_empty() {
        assert!(started.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    untouched(&root);
    assert_eq!(app.runs(0).await[0]["reason"], "cancelled");
}

#[tokio::test]
async fn a_finished_run_can_be_undone_and_brought_back_by_its_owner_only() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path(), script(leak(vec![verdict("PASS", "DONE")]))).await;
    let root = seed(dir.path());
    let (_, done) = app.ask().await;
    assert_eq!(done["final_state"], "DONE", "{done}");
    assert_eq!(
        std::fs::read_to_string(root.join(REPORT)).unwrap(),
        new_report()
    );
    let run = app.runs(0).await.remove(0);
    assert_eq!(run["state"], "finished");
    assert_eq!(
        run["files"],
        json!([{"path": REPORT, "created": false, "left": false},
               {"path": SUMMARY, "created": true, "left": false}])
    );
    assert_eq!(app.decide(1, &run, "undo").await.0, 404);
    assert_eq!(app.decide(0, &run, "redo").await.0, 409);
    assert_eq!(app.decide(0, &run, "accept").await.0, 409);

    let (status, listed) = app.decide(0, &run, "undo").await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["runs"][0]["state"], "undone");
    untouched(&root);

    assert_eq!(app.decide(0, &run, "redo").await.0, 200);
    assert_eq!(
        std::fs::read_to_string(root.join(REPORT)).unwrap(),
        new_report()
    );
    assert!(root.join(SUMMARY).exists());

    std::fs::write(root.join(REPORT), "내가 직접 고쳤습니다.").unwrap();
    let (status, refused) = app.decide(0, &run, "undo").await;
    assert_eq!(status, 409);
    let told = refused["detail"].as_str().unwrap();
    assert!(told.contains(REPORT) && !told.contains(SUMMARY), "{told}");
    assert_eq!(
        std::fs::read_to_string(root.join(REPORT)).unwrap(),
        "내가 직접 고쳤습니다."
    );
    assert!(root.join(SUMMARY).exists(), "all or nothing");
}

const CHILD: &str = "LATTICE_TEST_AGENT_UNDO_DIR";

fn long(turn: usize) -> String {
    format!("{turn}번째로 쓰는 긴 보고서입니다.\n").repeat(9_000)
}

/// Runs in a process of its own that the other test kills. Alone it does nothing.
#[tokio::test(flavor = "multi_thread")]
async fn an_application_that_writes_until_it_is_killed() {
    let _turn = turns::take().await;
    let Ok(dir) = std::env::var(CHILD) else {
        return;
    };
    let writes: Reply = Arc::new(|turn| {
        Some(match turn {
            0 => plan(),
            turn if turn % 2 == 1 => write(REPORT, &long(turn)),
            turn => write(&format!("보관함/{turn}/요약.md"), &long(turn)),
        })
    });
    let app = App::open(Path::new(&dir), writes).await;
    let _ = app.ask().await;
    tokio::time::sleep(Duration::from_secs(60)).await;
}

fn start(dir: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "an_application_that_writes_until_it_is_killed"])
        .env(CHILD, dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn files(root: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut open = vec![root.to_path_buf()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path.clone());
            }
            found.insert(path.strip_prefix(root).unwrap().to_path_buf());
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_application_leaves_no_damaged_file() {
    let _turn = turns::take().await;
    let mut damaged_before_recovery = 0;
    for round in 0..12u64 {
        let dir = tempfile::tempdir().unwrap();
        let root = seed(dir.path());
        std::fs::write(root.join("그대로.bin"), [0xb0, 0xa1, 0xff, 0x00]).unwrap();
        let before = files(&root);
        let mut child = start(dir.path());
        let started = Instant::now();
        while std::fs::read_to_string(root.join(REPORT)).is_ok_and(|text| text == ORIGINAL) {
            assert!(started.elapsed() < Duration::from_secs(60), "never wrote");
            std::thread::sleep(Duration::from_micros(200));
        }
        std::thread::sleep(Duration::from_micros(round * 3_700));
        child.kill().unwrap();
        child.wait().unwrap();
        let left = std::fs::read(root.join(REPORT)).unwrap();
        damaged_before_recovery += usize::from(left != ORIGINAL.as_bytes());

        let app = App::open(dir.path(), script(&[])).await;
        assert_eq!(app.root(), root);
        assert_eq!(
            std::fs::read_to_string(root.join(REPORT)).unwrap(),
            ORIGINAL,
            "round {round}"
        );
        assert_eq!(
            std::fs::read(root.join("그대로.bin")).unwrap(),
            [0xb0, 0xa1, 0xff, 0x00]
        );
        assert_eq!(files(&root), before, "round {round}");
        let run = app.runs(0).await.remove(0);
        assert_eq!(run["state"], "restored", "{run}");
        assert_eq!(run["reason"], "interrupted");
    }
    assert!(damaged_before_recovery > 6, "{damaged_before_recovery}");
}

#[tokio::test]
async fn what_someone_changed_after_the_crash_is_kept_and_asked_about() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let root = seed(dir.path());
    let mut child = start(dir.path());
    let started = Instant::now();
    while !root.join("보관함").exists() {
        assert!(started.elapsed() < Duration::from_secs(60), "never wrote");
        std::thread::sleep(Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::write(root.join(REPORT), "크래시 뒤에 내가 고침").unwrap();

    let app = App::open(dir.path(), script(&[])).await;
    assert_eq!(
        std::fs::read_to_string(root.join(REPORT)).unwrap(),
        "크래시 뒤에 내가 고침"
    );
    assert!(!root.join("보관함").exists());
    let run = app.runs(0).await.remove(0);
    assert_eq!(run["state"], "needs_review");
    assert_eq!(run["needs_review"], true);
    let reviews = app.reviews().await;
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0]["title"], ASKED);
    assert!(reviews[0]["summary"].as_str().unwrap().contains(REPORT));
    let (status, listed) = app.decide(0, &run, "accept").await;
    assert_eq!(status, 200);
    assert_eq!(listed["runs"][0]["state"], "reviewed");
}

#[tokio::test]
async fn a_stranger_sees_and_changes_nothing() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = product(dir.path(), EMAILS);
    let router = product_router(&state);
    for (method, path) in [
        (Method::GET, "/api/agent/changes"),
        (Method::POST, "/api/agent/changes/change-1/undo"),
        (Method::POST, "/api/agent/changes/change-1/redo"),
        (Method::POST, "/api/agent/changes/change-1/accept"),
    ] {
        let (status, _, _) = request(&router, method, path, "nobody", None, json!({})).await;
        assert_eq!(status.as_u16(), 401, "{path}");
    }
}
