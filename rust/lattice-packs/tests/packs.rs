//! Packs from a signed bundle to a result, with a native pack that tries to break out.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_packs::packs::{InputFile, Order, Packs, Setup};
use lattice_packs::runs::{Finished, State};
use lattice_packs::secret::InstallSecret;
use lattice_packs::services::{Caller, Services};
use lattice_packs::trust::Trust;
use lattice_plugin_api::bundle::Draft;
use lattice_plugin_api::signature::{Ed25519Signer, Signer};
use lattice_plugin_api::types::{
    Bytes, ErrorCode, HttpRequest, HttpResponse, PackError, PackResult, TrustLabel,
};
use serde_json::{json, Value};

const TARGET: &str = "aarch64-apple-darwin";
const ID: &str = "rogue-native";

/// Answers every request and remembers it.
#[derive(Default)]
struct App {
    asked: Mutex<Vec<String>>,
    decided: Mutex<Vec<(String, bool)>>,
}

impl Services for App {
    fn http(
        &self,
        _: &Caller,
        pack: &str,
        request: &HttpRequest,
        _: bool,
    ) -> PackResult<HttpResponse> {
        self.asked
            .lock()
            .expect("lock")
            .push(format!("{pack} {} {}", request.method, request.url));
        Ok(HttpResponse {
            status: 200,
            url: request.url.clone(),
            headers: Vec::new(),
            body: Bytes::default(),
            label: TrustLabel::user_direct(),
        })
    }

    fn decided(&self, _: &Caller, _: &str, effect: &str, approved: bool) -> PackResult<()> {
        let mut decided = self.decided.lock().expect("lock");
        decided.push((effect.into(), approved));
        Ok(())
    }
}

struct Bench {
    folder: tempfile::TempDir,
    packs: Arc<Packs>,
    app: Arc<App>,
    signer: Ed25519Signer,
}

fn manifest(native: &Value, version: &str) -> Value {
    json!({
        "schema": "lattice.pack.v1",
        "id": ID,
        "version": version,
        "kind": "native",
        "pool": "data",
        "protocol": {"major": 3, "minor": 0},
        "name": {"en": "Rogue", "ko": "말썽"},
        "description": {"en": "Breaks rules.", "ko": "규칙을 어깁니다."},
        "license": "MIT",
        "limits": {"memory_mib": 256, "timeout_ms": 2000, "output_mib": 1},
        "capabilities": {
            "http": {"methods": ["GET", "POST"], "hosts": ["api.example.com"]},
            "store": {"durability": "authoritative", "max_mib": 1, "encrypted": true},
            "native": native
        },
        "effects": [
            {"kind": "http.send", "grade": "a4", "title": {"en": "Send", "ko": "전송"}},
            {"kind": "note.write", "grade": "a3", "title": {"en": "Write", "ko": "쓰기"}}
        ],
        "actions": [{
            "name": "try",
            "title": {"en": "Try", "ko": "시도"},
            "description": {"en": "Tries.", "ko": "시도합니다."},
            "input": {"type": "object", "additionalProperties": true, "properties": {}},
            "output": {
                "type": "object", "properties": {"answer": {}}, "additionalProperties": false
            },
            "inputs": [{"slot": "file", "media_types": ["text/plain"], "required": false}],
            "effects": ["http.send", "note.write"]
        }]
    })
}

fn program() -> PathBuf {
    let test = std::env::current_exe().expect("own path");
    let folder = test
        .ancestors()
        .find(|folder| folder.join("examples").is_dir())
        .expect("target folder");
    folder.join("examples/rogue_native")
}

fn caller(user: &str) -> Caller {
    Caller {
        user: user.into(),
        workspace: "home".into(),
    }
}

impl Bench {
    fn new(native: &Value) -> Self {
        let bench = Self::empty();
        let bundle = bench.bundle(&manifest(native, "1.0.0"));
        bench.packs.install(&bundle, false).expect("installed");
        bench.agree();
        bench
    }

    fn empty() -> Self {
        let folder = tempfile::tempdir().expect("folder");
        let signer = Ed25519Signer::from_seed(&[7; 32]);
        let app = Arc::new(App::default());
        let root = folder.path().join("packs");
        let trust = Trust::with_shipped(&root.join("trust.json"), Some(signer.public_key()));
        let setup = Setup {
            root,
            shipped: Some(folder.path().join("shipped")),
            plugin_host: None,
            memory: 32 << 30,
            target: TARGET.into(),
        };
        let secret = InstallSecret::new([9; 32]);
        let services = Arc::clone(&app) as Arc<dyn Services>;
        let packs = Packs::open(setup, &secret, trust.expect("trust"), services).expect("packs");
        Self {
            packs: Arc::new(packs),
            app,
            signer,
            folder,
        }
    }

    fn bundle(&self, manifest: &Value) -> PathBuf {
        let folder = self.folder.path().join("draft");
        if folder.exists() {
            std::fs::remove_dir_all(&folder).expect("removed");
        }
        let programs = folder.join("bin").join(TARGET);
        std::fs::create_dir_all(&programs).expect("folder");
        std::fs::copy(program(), programs.join(ID)).expect("program");
        std::fs::write(folder.join("pack.json"), manifest.to_string()).expect("manifest");
        let shipped = self.folder.path().join("shipped");
        std::fs::create_dir_all(&shipped).expect("folder");
        let path = shipped.join(format!("{ID}.latticepack"));
        let file = std::fs::File::create(&path).expect("file");
        let draft = Draft::pack(&folder).expect("draft");
        draft.write(&[&self.signer], None, file).expect("signed");
        path
    }

    fn agree(&self) {
        let rights = self.packs.list().expect("list")[0].rights.clone();
        self.packs.enable(ID, &rights).expect("enabled");
    }

    fn order(&self, input: Value) -> Order {
        Order {
            pack: ID.into(),
            action: "try".into(),
            input,
            files: Vec::new(),
            locale: "ko".into(),
            utc_offset_minutes: 540,
            label: TrustLabel::user_direct(),
        }
    }

    fn run_as(&self, user: &str, order: Order) -> Result<Finished, PackError> {
        let run = self.packs.start(&caller(user), order)?;
        let limit = Instant::now() + Duration::from_secs(20);
        while run.is_running() {
            assert!(Instant::now() < limit, "the run does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
        match run.view().state {
            State::Done { result } => Ok(*result),
            State::Failed { error } => Err(error),
            State::Running => unreachable!("it ended"),
        }
    }

    fn run(&self, input: Value) -> Result<Value, PackError> {
        self.run_as("a", self.order(input))
            .map(|done| done.output["answer"].clone())
    }

    fn answer_next(&self, approve: bool) -> std::thread::JoinHandle<String> {
        let packs = Arc::clone(&self.packs);
        std::thread::spawn(move || loop {
            if let Some(question) = packs.approvals.open(&caller("a")).pop() {
                assert!(packs.approvals.open(&caller("b")).is_empty());
                assert!(!packs.approvals.answer(&caller("b"), &question.id, true));
                assert!(packs.approvals.answer(&caller("a"), &question.id, approve));
                return question.kind;
            }
            std::thread::sleep(Duration::from_millis(5));
        })
    }
}

fn code<T: std::fmt::Debug>(result: Result<T, PackError>) -> ErrorCode {
    result.expect_err("refused").code
}

#[test]
fn a_pack_sees_its_files_and_nothing_else() {
    let bench = Bench::new(&json!({}));
    let note = bench.folder.path().join("note.txt");
    std::fs::write(&note, "hello").expect("write");
    let mut order = bench.order(json!({"deed": "blob"}));
    order.files.push(InputFile {
        slot: "file".into(),
        name: "note.txt".into(),
        media_type: "text/plain".into(),
        path: note.clone(),
        label: TrustLabel::user_direct(),
    });
    let done = bench.run_as("a", order).expect("ran");
    assert_eq!(done.output["answer"], json!(["hello", "ell"]));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let address = listener.local_addr().expect("address").to_string();
    let home = std::env::var("HOME").expect("home");
    let secret = bench.folder.path().join("packs/records.sqlite3");
    let outside = bench.folder.path().join("planted");
    for (deed, target) in [
        ("read", note.to_string_lossy().into_owned()),
        ("read", secret.to_string_lossy().into_owned()),
        ("list", home),
        ("write", outside.to_string_lossy().into_owned()),
        ("connect", address),
        ("connect", "1.1.1.1:443".into()),
        ("start", "/bin/ls".into()),
    ] {
        let answer = bench.run(json!({"deed": deed, "target": target}));
        assert_eq!(answer, Ok(json!(false)), "{deed} {target}");
    }
    assert!(!outside.exists());
    let names = bench.run(json!({"deed": "environment"})).expect("names");
    assert!(!names.to_string().contains("USER"), "{names}");
}

#[test]
fn what_the_manifest_names_is_there() {
    let bench = Bench::new(&json!({"loopback": true, "child_processes": ["ls"]}));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let address = listener.local_addr().expect("address").to_string();
    for (deed, target, works) in [
        ("connect", address.as_str(), true),
        ("connect", "1.1.1.1:443", false),
        ("start", "/bin/ls", true),
    ] {
        let answer = bench.run(json!({"deed": deed, "target": target}));
        assert_eq!(answer, Ok(json!(works)), "{deed} {target}");
    }
}

#[test]
fn nothing_that_a_pack_started_outlives_it() {
    let bench = Bench::new(&json!({"child_processes": ["sleep"]}));
    let left = bench.run(json!({"deed": "leave"})).expect("done");
    let left = &left["Ok"];
    let pid = left.as_u64().expect("a program was started").to_string();
    let lives = || {
        let shown = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .expect("ps");
        !shown.stdout.is_empty() && !shown.stdout.starts_with(b"Z")
    };
    assert!(lives());
    bench.packs.disable(ID).expect("off");
    let limit = Instant::now() + Duration::from_secs(5);
    while lives() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!lives());
}

#[test]
fn a_run_ends_at_its_limits_and_the_next_one_works() {
    let bench = Bench::new(&json!({}));
    assert_eq!(
        code(bench.run(json!({"deed": "forever"}))),
        ErrorCode::TimedOut
    );
    assert_eq!(
        code(bench.run(json!({"deed": "memory"}))),
        ErrorCode::LimitExceeded
    );
    assert_eq!(
        code(bench.run(json!({"deed": "crash"}))),
        ErrorCode::Unavailable
    );
    assert_eq!(
        code(bench.run(json!({"deed": "noise"}))),
        ErrorCode::Unavailable
    );

    let run = bench
        .packs
        .start(&caller("a"), bench.order(json!({"deed": "forever"})))
        .expect("started");
    assert!(bench.packs.runs.find(&caller("b"), &run.id).is_none());
    run.cancel();
    let limit = Instant::now() + Duration::from_secs(8);
    while run.is_running() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!run.is_running());
    assert!(bench.run(json!({"deed": "pid"})).is_ok());
}

#[test]
fn a_process_is_kept_for_one_person_only() {
    let bench = Bench::new(&json!({}));
    let pid = |user: &str| {
        let order = bench.order(json!({"deed": "pid"}));
        bench.run_as(user, order).expect("ran").output["answer"].clone()
    };
    let first = pid("a");
    assert_eq!(pid("a"), first);
    assert_ne!(pid("b"), first);
    assert_eq!(pid("a"), first);
    assert_eq!(bench.packs.native().idle(), 2);
    lattice_base::runtime::epoch::advance_policy();
    assert_ne!(pid("a"), first);
    bench.packs.disable(ID).expect("disabled");
    assert_eq!(bench.packs.native().idle(), 0);
    let refused = bench
        .packs
        .start(&caller("a"), bench.order(json!({"deed": "pid"})));
    assert_eq!(code(refused), ErrorCode::Denied);
}

#[test]
fn only_real_files_of_the_work_folder_come_back() {
    let bench = Bench::new(&json!({}));
    let order = bench.order(json!({"deed": "file", "target": "made"}));
    let done = bench.run_as("a", order).expect("ran");
    assert_eq!(done.files[0].name, "result.txt");
    assert_eq!(
        std::fs::read_to_string(&done.files[0].path).expect("file"),
        "made"
    );
    bench.packs.native().stop_idle(None);
    for (deed, target) in [
        ("link", "/etc/hosts"),
        ("outside", "/etc/hosts"),
        ("outside", "../in"),
        ("outside", "tmp"),
    ] {
        let answer = bench.run(json!({"deed": deed, "target": target}));
        assert!(answer.is_err(), "{deed} {target}: {answer:?}");
    }
}

#[test]
fn sending_needs_the_owner_and_a_named_host() {
    let bench = Bench::new(&json!({}));
    let fetch = |method: &str, url: &str| {
        bench.run(json!({"deed": "fetch", "method": method, "target": url}))
    };
    let url = "https://api.example.com/x";
    assert_eq!(fetch("GET", url), Ok(json!(200)));
    assert_eq!(
        code(fetch("GET", "https://evil.example.com/")),
        ErrorCode::Denied
    );
    assert_eq!(code(fetch("DELETE", url)), ErrorCode::Denied);

    let answered = bench.answer_next(false);
    assert_eq!(code(fetch("POST", url)), ErrorCode::Denied);
    assert_eq!(answered.join().expect("answered"), "http.send");
    let answered = bench.answer_next(true);
    assert_eq!(fetch("POST", url), Ok(json!(200)));
    answered.join().expect("answered");
    assert_eq!(bench.app.asked.lock().expect("lock").len(), 2);

    let answered = bench.answer_next(true);
    let effect = |kind: &str| bench.run(json!({"deed": "effect", "target": kind}));
    assert_eq!(effect("note.write"), Ok(json!(true)));
    answered.join().expect("answered");
    assert_eq!(code(effect("other")), ErrorCode::Denied);
    assert_eq!(code(bench.run(json!({"deed": "graph"}))), ErrorCode::Denied);
    let decided = bench.app.decided.lock().expect("lock").clone();
    let expected = [
        ("http.send", false),
        ("http.send", true),
        ("note.write", true),
    ];
    assert_eq!(decided, expected.map(|(kind, yes)| (kind.to_owned(), yes)));
}

#[test]
fn records_are_sealed_and_go_with_the_pack() {
    let bench = Bench::new(&json!({}));
    let store = |value: &str| bench.run(json!({"deed": "store", "target": value}));
    assert_eq!(store("find-this-secret"), Ok(json!([1, 1])));
    assert_eq!(store("find-this-secret"), Ok(json!([2, 2])));
    assert_eq!(
        code(store(&"x".repeat(1024 * 1024 + 1))),
        ErrorCode::LimitExceeded
    );
    let root = bench.folder.path().join("packs");
    for file in ["records.sqlite3", "records.sqlite3-wal"] {
        let bytes = std::fs::read(root.join(file)).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("find-this-secret"), "{file}");
    }
    assert!(bench.packs.records_size("home", ID).expect("size") > 0);
    bench.packs.remove(ID, true).expect("removed");
    assert_eq!(bench.packs.records_size("home", ID), Ok(0));
}

#[test]
fn other_rights_need_a_new_consent_and_a_revoked_key_stops_its_packs() {
    let bench = Bench::empty();
    bench.bundle(&manifest(&json!({}), "1.0.0"));
    let offered = bench.packs.list().expect("list").remove(0);
    assert!(!offered.installed && !offered.enabled);
    bench.packs.install_shipped(ID).expect("installed");
    let refused = bench
        .packs
        .start(&caller("a"), bench.order(json!({"deed": "pid"})));
    assert_eq!(code(refused), ErrorCode::Denied);
    bench.agree();
    assert!(bench.run(json!({"deed": "pid"})).is_ok());

    bench.bundle(&manifest(&json!({"loopback": true}), "1.1.0"));
    let known = bench.packs.list().expect("list").remove(0);
    assert_eq!(known.update.as_deref(), Some("1.1.0"));
    bench.packs.install_shipped(ID).expect("updated");
    let known = bench.packs.list().expect("list").remove(0);
    assert!(known.enabled && !known.agreed);
    assert_eq!(code(bench.run(json!({"deed": "pid"}))), ErrorCode::Denied);
    assert_eq!(
        code(bench.packs.enable(ID, &offered.rights)),
        ErrorCode::Conflict
    );
    bench.packs.rollback(ID).expect("rolled back");
    assert!(bench.run(json!({"deed": "pid"})).is_ok());

    let bundle = bench
        .folder
        .path()
        .join(format!("shipped/{ID}.latticepack"));
    let mut bytes = std::fs::read(&bundle).expect("bundle");
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&bundle, bytes).expect("write");
    assert!(bench.packs.install_shipped(ID).is_err());
}

#[test]
fn a_key_that_the_owner_added_can_be_taken_back() {
    let bench = Bench::empty();
    let other = Ed25519Signer::from_seed(&[8; 32]);
    let bundle = bench.bundle(&manifest(&json!({}), "1.0.0"));
    let draft = Draft::pack(&bench.folder.path().join("draft")).expect("draft");
    let file = std::fs::File::create(&bundle).expect("file");
    draft.write(&[&other], None, file).expect("signed");
    assert_eq!(code(bench.packs.install(&bundle, false)), ErrorCode::Denied);

    let key = lattice_plugin_api::checksum::Checksum(other.public_key()).to_string();
    bench.packs.trust_key(&key, "A friend").expect("trusted");
    bench.packs.install(&bundle, false).expect("installed");
    bench.agree();
    assert!(bench.run(json!({"deed": "pid"})).is_ok());
    assert_eq!(bench.packs.revoke_key(&key), Ok(vec![ID.to_owned()]));
    assert_eq!(code(bench.run(json!({"deed": "pid"}))), ErrorCode::NotFound);
    assert!(Path::new(&bundle).exists());
}

#[test]
fn a_new_program_brings_its_packs_along() {
    let bench = Bench::empty();
    bench.bundle(&manifest(&json!({}), "1.0.0"));
    bench.packs.install_shipped(ID).expect("installed");
    bench.agree();
    let next = Ed25519Signer::from_seed(&[8; 32]);
    let bundle = bench.bundle(&manifest(&json!({}), "1.1.0"));
    let draft = Draft::pack(&bench.folder.path().join("draft")).expect("draft");
    let file = std::fs::File::create(&bundle).expect("file");
    draft.write(&[&next], None, file).expect("signed");

    let root = bench.folder.path().join("packs");
    let key = Some(next.public_key());
    let trust = Trust::with_shipped(&root.join("trust.json"), key).expect("trust");
    let setup = Setup {
        root,
        shipped: Some(bench.folder.path().join("shipped")),
        plugin_host: None,
        memory: 32 << 30,
        target: TARGET.into(),
    };
    let services = Arc::clone(&bench.app) as Arc<dyn Services>;
    let open = |trust| {
        let services = Arc::clone(&services);
        Packs::open(setup.clone(), &InstallSecret::new([9; 32]), trust, services).expect("packs")
    };
    let packs = open(trust);
    let known = packs.list().expect("list").remove(0);
    assert_eq!(known.manifest.version, "1.1.0");
    assert!(known.installed && known.enabled && known.agreed && known.previous);

    let before = Ed25519Signer::from_seed(&[7; 32]).public_key();
    let before = lattice_plugin_api::checksum::Checksum(before).to_string();
    packs.trust_key(&before, "Before").expect("trusted");
    packs.rollback(ID).expect("the version before");
    drop(packs);
    let trust = Trust::with_shipped(&setup.root.join("trust.json"), key).expect("trust");
    let known = open(trust).list().expect("list").remove(0);
    assert_eq!(known.manifest.version, "1.0.0");
    assert_eq!(known.update.as_deref(), Some("1.1.0"));
}

#[test]
fn a_full_input_pipe_times_out_and_releases_the_worker() {
    let bench = Bench::new(&json!({}));
    let old = bench.run(json!({"deed":"pause_input"})).unwrap();
    let start = Instant::now();
    let answer = bench.run(json!({"deed":"pid","target":"x".repeat(512*1024)}));
    assert_eq!(code(answer), ErrorCode::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(9));
    let new = bench.run(json!({"deed":"pid"})).unwrap();
    assert_ne!(old, new);
}
