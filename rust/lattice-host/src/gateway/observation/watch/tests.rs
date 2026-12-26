use super::*;
use lattice_base::store::perception::LONGEST_HOURS;
use lattice_computer::clipboard::ClipboardAccess;
use lattice_computer::stub::{ScriptedControl, SyntheticScreen};
use lattice_harness_api::computer::{DisplayInfo, LogicalRect, UiElement, UiSnapshot};
use lattice_harness_api::memory::{MemoryQuery, MemoryStore};

const HOUR: i64 = 3_600_000;

#[derive(Default)]
struct Copied {
    change: i64,
    app: String,
    text: Option<String>,
    reads: u32,
}

/// A clipboard of the test. The one of the person is never touched.
#[derive(Default, Clone)]
struct Board(Arc<Mutex<Copied>>);

impl Board {
    fn copy(&self, app: &str, text: Option<&str>) {
        let mut board = lock(&self.0);
        board.change += 1;
        board.app = app.into();
        board.text = text.map(str::to_owned);
    }
}

impl Clipboard for Board {
    fn access(&self) -> ClipboardAccess {
        ClipboardAccess::Ready
    }
    fn change(&self) -> Option<i64> {
        Some(lock(&self.0).change)
    }
    fn front(&self) -> Option<String> {
        Some(lock(&self.0).app.clone())
    }
    fn text(&self) -> Option<String> {
        let mut board = lock(&self.0);
        board.reads += 1;
        board.text.clone()
    }
}

fn window(app: &str, title: &str, lines: &[&str]) -> UiSnapshot {
    let elements = lines.iter().enumerate().map(|(row, line)| UiElement {
        id: format!("line{row}"),
        role: "AXStaticText".into(),
        label: (*line).into(),
        value: None,
        frame: LogicalRect {
            x: 10.0,
            y: 10.0 + row as f64 * 30.0,
            width: 380.0,
            height: 20.0,
        },
        enabled: true,
        focused: false,
        secure: false,
        actions: Vec::new(),
        children: Vec::new(),
    });
    UiSnapshot {
        app_bundle_id: app.into(),
        app_name: "App".into(),
        window_title: title.into(),
        elements: elements.collect(),
        display: DisplayInfo {
            display_id: 1,
            scale_factor: 1.0,
            pixel_width: 400,
            pixel_height: 400,
            logical: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 400.0,
            },
        },
        truncated: false,
        captured_ms: 0,
    }
}

fn desktop(seen: UiSnapshot) -> ScriptedControl {
    let area = seen.display.logical;
    let screen = SyntheticScreen::new(seen.display, [9, 9, 9, 255])
        .with_window(&seen.app_bundle_id.clone(), area);
    ScriptedControl::new(seen, screen).unwrap()
}

fn observation(folder: &Path, board: &Board, settings: Settings) -> Arc<Observation> {
    settings.save(folder).unwrap();
    Arc::new(Observation::new(Parts {
        data_dir: folder.to_path_buf(),
        policy: DefaultPolicyEngine::new(
            crate::worker_gateway::settings::HarnessSettings::new(folder, folder).policy_config(),
        ),
        switch: AtomicKillSwitch::new(),
        eyes: Box::new(|| panic!("the test hands over its own desktop")),
        clipboard: Box::new(board.clone()),
    }))
}

fn on(source: Source) -> Settings {
    Settings {
        screen: source == Source::Screen,
        clipboard: source == Source::Clipboard,
        terminal: source == Source::Terminal,
        browser: source == Source::Browser,
        ..Settings::default()
    }
}

fn texts(observation: &Observation) -> Vec<String> {
    let found = observation.find(None, "", 99).unwrap();
    found.into_iter().map(|item| item.text).collect()
}

/// Moves everything that was noticed into the past, as if hours had gone by.
fn age(folder: &Path, by: i64) {
    let conn = rusqlite::Connection::open(folder.join(PERCEPTION)).unwrap();
    conn.execute(
        "UPDATE perceptions SET first_ms = first_ms - ?1, last_ms = last_ms - ?1, expires_ms = expires_ms - ?1",
        [by],
    )
    .unwrap();
}

#[tokio::test]
async fn a_look_keeps_only_facts_and_preferences_and_no_secrets() {
    let folder = tempfile::tempdir().unwrap();
    let watching = observation(folder.path(), &Board::default(), on(Source::Screen));
    let control = desktop(window(
        "com.apple.Notes",
        "메모",
        &[
            "정기 회의: 매주 화요일 10시",
            "파일 편집 보기",
            "비밀번호: 호랑이123",
            "카드: 4111 1111 1111 1111",
        ],
    ));
    let eyes = control.client(AtomicKillSwitch::new());
    watching.look(eyes.as_ref()).await.unwrap();
    assert_eq!(texts(&watching), ["정기 회의: 매주 화요일 10시"]);
    assert_eq!(watching.last()[&Source::Screen], "kept");
}

#[tokio::test]
async fn excluded_private_and_stopped_desktops_are_not_read() {
    let folder = tempfile::tempdir().unwrap();
    let line = &["정기 회의: 매주 화요일 10시"];
    let settings = Settings {
        browser: true,
        excluded: vec!["인사 기록".into()],
        ..on(Source::Screen)
    };
    let watching = observation(folder.path(), &Board::default(), settings);
    for (app, title) in [
        ("com.1password.1password", "Vault"),
        ("com.apple.Notes", "2026 인사 기록"),
        ("com.google.Chrome", "새 탭 - Chrome (시크릿 모드)"),
        ("ai.lattice.desktop", "설정"),
    ] {
        let control = desktop(window(app, title, line));
        let eyes = control.client(AtomicKillSwitch::new());
        watching.look(eyes.as_ref()).await.unwrap();
        assert_eq!(watching.last()[&Source::Screen], "excluded", "{app}");
    }
    let control = desktop(window("com.google.Chrome", "3분기 계획", line));
    let eyes = control.client(AtomicKillSwitch::new());
    watching.parts.switch.engage("test");
    watching.look(eyes.as_ref()).await.unwrap();
    assert!(texts(&watching).is_empty());
    assert!(!folder.path().join(PERCEPTION).exists());
}

#[tokio::test]
async fn the_title_of_a_browser_is_noticed_without_its_page() {
    let folder = tempfile::tempdir().unwrap();
    let watching = observation(folder.path(), &Board::default(), on(Source::Browser));
    let line = &["정기 회의: 매주 화요일 10시"];
    for (app, title) in [
        ("com.google.Chrome", "3분기 계획 - 문서"),
        ("com.apple.Notes", "메모"),
    ] {
        let control = desktop(window(app, title, line));
        let eyes = control.client(AtomicKillSwitch::new());
        watching.look(eyes.as_ref()).await.unwrap();
    }
    assert_eq!(texts(&watching), ["3분기 계획 - 문서"]);
}

#[tokio::test]
async fn a_repeated_fact_waits_for_a_person_and_a_rejected_one_never_returns() {
    let folder = tempfile::tempdir().unwrap();
    let watching = observation(folder.path(), &Board::default(), on(Source::Screen));
    let fact = "정기 회의: 매주 화요일 10시";
    let control = desktop(window("com.apple.Notes", "메모", &[fact]));
    let eyes = control.client(AtomicKillSwitch::new());
    let memory = watching.memory().unwrap();
    for seen in 1..REPEATS {
        watching.look(eyes.as_ref()).await.unwrap();
        watching.look(eyes.as_ref()).await.unwrap();
        assert!(memory.pending_reviews().unwrap().is_empty(), "seen {seen}");
        age(folder.path(), HOUR);
    }
    watching.look(eyes.as_ref()).await.unwrap();
    let waiting = memory.pending_reviews().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        (waiting[0].text.as_str(), waiting[0].reason.as_str()),
        (fact, SCREEN_REASON)
    );
    let query = MemoryQuery {
        text: fact.into(),
        tiers: Vec::new(),
        top_k: 9,
        min_confidence: 0.0,
        verified_only: true,
        session: None,
    };
    assert!(memory.recall(query).await.unwrap().is_empty());

    memory.reject_review(&waiting[0].memory_id).unwrap();
    for _day in 0..2 {
        age(folder.path(), i64::from(LONGEST_HOURS) * HOUR);
        assert!(texts(&watching).is_empty(), "expired");
        for _ in 0..REPEATS + 1 {
            watching.look(eyes.as_ref()).await.unwrap();
            age(folder.path(), HOUR);
        }
        assert!(memory.pending_reviews().unwrap().is_empty());
    }
}

#[test]
fn a_copy_of_a_password_manager_is_not_even_read() {
    let folder = tempfile::tempdir().unwrap();
    let board = Board::default();
    let watching = observation(folder.path(), &board, on(Source::Clipboard));
    board.copy("com.apple.Notes", Some("켜기 전에 복사한 글"));
    let mut last = board.change();
    let mut before = board.front();
    watching.copied(&mut last, &mut before);
    board.copy("com.bitwarden.desktop", Some("Tr0ub4dor&3"));
    watching.copied(&mut last, &mut before);
    board.copy("com.apple.Notes", Some("관리자에서 바로 돌아온 뒤"));
    watching.copied(&mut last, &mut before);
    assert_eq!(lock(&board.0).reads, 0, "nothing was read");
    board.copy("com.apple.Notes", None);
    watching.copied(&mut last, &mut before);
    assert_eq!(watching.last()[&Source::Clipboard], "dropped");
    board.copy("com.apple.Notes", Some("번역 계약 초안"));
    watching.copied(&mut last, &mut before);
    watching.copied(&mut last, &mut before);
    assert_eq!(texts(&watching), ["번역 계약 초안"]);
    watching.change(Settings::default()).unwrap();
    assert!(texts(&watching).is_empty(), "turning it off deletes");
    board.copy("com.apple.Notes", Some("끈 뒤의 글"));
    watching.copied(&mut last, &mut before);
    assert!(texts(&watching).is_empty());
}

#[tokio::test]
async fn what_was_copied_before_the_opt_in_is_not_taken() {
    let folder = tempfile::tempdir().unwrap();
    let board = Board::default();
    board.copy("com.apple.Notes", Some("켜기 전에 복사한 글"));
    let watching = observation(folder.path(), &board, on(Source::Clipboard));
    let following = Arc::clone(&watching);
    let task = tokio::spawn(async move { following.follow_clipboard().await });
    tokio::time::sleep(CLIPBOARD_POLL * 2).await;
    assert!(texts(&watching).is_empty());
    board.copy("com.apple.Notes", Some("켠 뒤에 복사한 글"));
    for _ in 0..200 {
        tokio::time::sleep(CLIPBOARD_POLL / 10).await;
        if !texts(&watching).is_empty() {
            break;
        }
    }
    task.abort();
    assert_eq!(texts(&watching), ["켠 뒤에 복사한 글"]);
}

#[tokio::test]
async fn the_memory_is_tidied_only_while_nobody_needs_the_machine() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let folder = tempfile::tempdir().unwrap();
    let watching = observation(folder.path(), &Board::default(), Settings::default());
    let memory = watching.memory().unwrap();
    for run in ["1", "2"] {
        let episode = serde_json::json!({
            "run_id": run, "session": null, "task": "번역 계약서 정리", "success": true,
            "steps": [{"index": 0, "action": "read_file", "outcome": "ok", "success": true}],
            "failure_signature": null, "model": "local", "tokens": 1, "cost_usd": 0.0, "duration_ms": 1
        });
        memory
            .record_episode(serde_json::from_value(episode).unwrap())
            .await
            .unwrap();
    }
    let idle = Arc::new(AtomicBool::new(false));
    let (working, seen) = (Arc::clone(&watching), Arc::clone(&idle));
    let often = Duration::from_millis(5);
    let task = tokio::spawn(async move {
        working
            .consolidate_whenever(often, often, move || seen.load(Ordering::SeqCst))
            .await;
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(memory.pending_reviews().unwrap().is_empty());
    idle.store(true, Ordering::SeqCst);
    for _ in 0..200 {
        tokio::time::sleep(often).await;
        if !memory.pending_reviews().unwrap().is_empty() {
            break;
        }
    }
    task.abort();
    assert_eq!(memory.pending_reviews().unwrap().len(), 1);
}
