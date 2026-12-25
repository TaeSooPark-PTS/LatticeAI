use std::collections::BTreeMap;

use super::*;

const PICTURE: &str = "iVBORw0KGgo=";

fn install(home: &Path, repo: &str, files: &[(&str, usize)]) -> PathBuf {
    let folder = hf_models_root(home).join(repo);
    std::fs::create_dir_all(&folder).expect("folder");
    for (name, bytes) in files {
        std::fs::write(folder.join(name), vec![0u8; *bytes]).expect("file");
    }
    folder
}

fn small_eye(home: &Path) -> PathBuf {
    let files = [("see-Q4_K_M.gguf", 64), ("mmproj-see-Q8_0.gguf", 16)];
    install(home, "acme__see", &files)
}

/// A runtime whose engine tells what it was sent, on a device with `free` bytes left.
fn runtime(dir: &Path, free: u64, idle: Duration) -> ModelRuntime {
    let bin = super::super::servers::tests::fake_llama_server(dir, false);
    let path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{path}", bin.display());
    let env = BTreeMap::from([("PATH", path)]);
    let mut runtime = super::super::tests::runtime_with(env, &dir.join("home"));
    runtime.eye = Eye::new(runtime.servers.clone(), idle);
    runtime.eye.measure_with(Arc::new(move || Some(free)));
    runtime
}

async fn look(runtime: &ModelRuntime, question: &str) -> Result<String, Blind> {
    runtime
        .look_at(PICTURE, "Say what is there.", question, 64)
        .await
}

#[test]
fn only_a_small_installed_model_with_a_projector_is_an_eye() {
    let dir = tempfile::tempdir().expect("dir");
    let home = dir.path();
    assert_eq!(installed_eye(home), None);
    install(home, "acme__blind", &[("talk-Q4_K_M.gguf", 8)]);
    let large = install(home, "acme__large", &[("mmproj-large.gguf", 8)]);
    let weights = std::fs::File::create(large.join("large-Q4_K_M.gguf")).expect("large");
    weights.set_len(MOST_WEIGHTS).expect("a sparse file");
    assert_eq!(installed_eye(home), None);
    let folder = small_eye(home);
    let found = installed_eye(home).expect("the small one");
    assert_eq!((found.folder, found.bytes), (folder, 80));
}

#[tokio::test]
async fn a_picture_is_read_beside_the_chat_model_and_the_reader_goes_away_again() {
    let dir = tempfile::tempdir().expect("dir");
    let runtime = runtime(dir.path(), 64 * RESERVE, Duration::from_millis(1_200));
    assert_eq!(look(&runtime, "anything?").await, Err(Blind::Missing));
    small_eye(&dir.path().join("home"));
    let first = look(&runtime, "what is it?").await.expect("an answer");
    assert_eq!(
        first,
        format!("saw data:image/png;base64,{PICTURE} for what is it?")
    );
    let asked = Instant::now();
    look(&runtime, "and now?").await.expect("a second answer");
    assert!(
        asked.elapsed() >= Duration::from_millis(900),
        "one a second"
    );
    assert!(runtime.eye().is_open().await);
    assert!(runtime.servers().running("llamacpp").await.is_none());
    let log = std::fs::read_to_string(dir.path().join("home/logs/engines/llama-server-eye.log"))
        .expect("log");
    assert!(log.contains("--mmproj") && !log.contains(PICTURE));
    tokio::time::sleep(Duration::from_millis(2_000)).await;
    assert!(!runtime.eye().is_open().await, "nobody looked for a while");
    look(&runtime, "again?").await.expect("it comes back");
    runtime.shutdown().await;
    assert!(!runtime.eye().is_open().await);
}

#[tokio::test]
async fn the_chat_model_goes_first() {
    let dir = tempfile::tempdir().expect("dir");
    let runtime = Arc::new(runtime(dir.path(), 64 * RESERVE, IDLE));
    small_eye(&dir.path().join("home"));
    look(&runtime, "warm up").await.expect("an answer");
    let looking = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { look(&runtime, "slowly").await }
    });
    tokio::time::sleep(Duration::from_millis(1_400)).await;
    let writing = runtime.eye().writing();
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(!looking.is_finished(), "it left the picture and waits");
    drop(writing);
    let answer = looking.await.expect("task").expect("it looked again");
    assert!(answer.ends_with("slowly"));
    runtime.shutdown().await;
}

#[tokio::test]
async fn memory_decides_whether_it_starts_and_takes_it_away() {
    let dir = tempfile::tempdir().expect("dir");
    let runtime = runtime(dir.path(), RESERVE + WORKING_ROOM, IDLE);
    small_eye(&dir.path().join("home"));
    assert_eq!(look(&runtime, "now?").await, Err(Blind::Memory(80)));
    let room = RESERVE + WORKING_ROOM + 80;
    runtime.eye.measure_with(Arc::new(move || Some(room)));
    look(&runtime, "now?").await.expect("just enough");
    let held = WORKING_ROOM + 80;
    let eye = &runtime.eye.0;
    assert_eq!(eye.reclaimable_bytes(), held);
    assert_eq!(eye.reclaim(held, PressureLevel::L1Caution), 0);
    assert_eq!(eye.reclaim(held, PressureLevel::L2Warning), held);
    assert_eq!(eye.reclaim(held, PressureLevel::L2Warning), 0);
    assert!(!runtime.eye().is_open().await);
    look(&runtime, "and later?").await.expect("it starts again");
    runtime.shutdown().await;
}
