use lattice_base::resource::kv::SlotState;
use lattice_base::runtime::{
    epoch::{retire_workspace, ScopedKey},
    lock,
};
use lattice_harness_api::model::{ChatMessage, Role};

use super::super::pool::Trust;
use super::*;

struct Lab {
    engine: NativeEngine,
    trace: PathBuf,
    _dir: tempfile::TempDir,
}

impl Lab {
    async fn start(plan: Value, slots: u32, ram_gb: f64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let binary = install(dir.path());
        let model = dir.path().join("model.gguf");
        std::fs::write(&model, plan.to_string()).unwrap();
        let env = move |key: &str| match key {
            "LATTICEAI_ENGINE_MAX_SEQS" => Some(slots.to_string()),
            "LATTICEAI_ENGINE_CTX" => Some((16_384 * slots).to_string()),
            _ => None,
        };
        let engine = manager()
            .start_native(&binary, &model, None, ram_gb, &env)
            .await
            .unwrap();
        Self {
            engine,
            trace: dir.path().join("model.gguf.trace"),
            _dir: dir,
        }
    }

    fn count(&self, command: &str) -> usize {
        std::fs::read_to_string(&self.trace)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with(command))
            .count()
    }

    fn slots(&self, state: SlotState) -> usize {
        lock(&self.engine.pool.table).count(state)
    }

    async fn ask(&self, request: GenerationRequest) -> u64 {
        self.engine
            .generate(request)
            .await
            .unwrap()
            .usage
            .cache_read
    }

    async fn settled(&self) -> Trust {
        for _ in 0..200 {
            let trust = self.engine.pool.trust();
            if matches!(trust, Trust::Proven | Trust::Disabled) {
                return trust;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.engine.pool.trust()
    }
}

fn scope(workspace: &str, who: &str) -> String {
    ScopedKey::new(workspace, &[who, "session", "prefix"]).to_string()
}

fn request(key: &str, turns: &[(Role, &str)]) -> GenerationRequest {
    let messages = turns
        .iter()
        .map(|(role, text)| ChatMessage::text(*role, *text))
        .collect();
    let mut request = GenerationRequest::new(ModelId::new("test"), messages);
    request.cache_key = key.into();
    request.timeout_ms = 5_000;
    request
}

const DONE: &str = r#"{"final":"done"}"#;

#[tokio::test]
async fn the_next_turn_goes_on_where_the_last_one_ended() {
    let lab = Lab::start(json!({}), 2, 16.0).await;
    let key = scope("kv-next-turn", "ann");
    let system = "Answer in one line. ".repeat(20);
    let first = [(Role::System, system.as_str()), (Role::User, "one")];
    assert_eq!(lab.ask(request(&key, &first)).await, 0);
    let mut second = first.to_vec();
    second.extend([(Role::Assistant, DONE), (Role::User, "two")]);
    let cached = lab.ask(request(&key, &second)).await;
    assert!(cached as usize > system.len(), "{cached}");
    let edited = [(Role::System, system.as_str()), (Role::User, "uno")];
    assert!(lab.ask(request(&key, &edited)).await as usize > system.len());
    assert_eq!((lab.count("create_seq"), lab.count("rewind_seq")), (1, 1));
    assert_eq!(lab.slots(SlotState::Idle), 1);
    assert!(lab.engine.shutdown().await);
}

#[tokio::test]
async fn a_long_talk_is_copied_and_not_given_up_for_another() {
    let lab = Lab::start(json!({}), 2, 16.0).await;
    let key = scope("kv-copy", "ann");
    let system = "Answer in one line. ".repeat(20);
    let long = "A long question. ".repeat(60);
    let talk = [(Role::System, system.as_str()), (Role::User, long.as_str())];
    let other = [(Role::System, system.as_str()), (Role::User, "short")];
    assert_eq!(lab.ask(request(&key, &talk)).await, 0);
    assert!(lab.ask(request(&key, &other)).await as usize >= system.len());
    assert!(lab.ask(request(&key, &talk)).await as usize > long.len());
    assert_eq!((lab.count("create_seq"), lab.count("fork_seq")), (1, 1));
}

#[tokio::test]
async fn nobody_goes_on_in_the_prompt_of_another_scope() {
    let lab = Lab::start(json!({}), 2, 16.0).await;
    let question = "The same question. ".repeat(20);
    let turns = [(Role::User, question.as_str())];
    for key in [
        scope("kv-scopes", "ann"),
        scope("kv-scopes", "bob"),
        scope("kv-elsewhere", "ann"),
        "not a scoped key".into(),
        String::new(),
    ] {
        assert_eq!(lab.ask(request(&key, &turns)).await, 0, "{key}");
    }
    assert_eq!(lab.count("create_seq"), 5);
    assert_eq!(lab.count("fork_seq") + lab.count("append_tokens"), 0);
}

#[tokio::test]
async fn a_withdrawn_prompt_is_dropped_and_read_again() {
    let lab = Lab::start(json!({}), 2, 16.0).await;
    let question = "What does the contract say? ".repeat(20);
    let turns = [(Role::User, question.as_str())];
    let old = scope("kv-withdrawn", "ann");
    lab.ask(request(&old, &turns)).await;
    assert!(lab.ask(request(&old, &turns)).await > 0);
    retire_workspace("kv-withdrawn");
    assert_eq!(lab.ask(request(&old, &turns)).await, 0);
    let new = scope("kv-withdrawn", "ann");
    assert_eq!(lab.ask(request(&new, &turns)).await, 0);
    assert!(lab.ask(request(&new, &turns)).await > 0);
    assert_eq!(
        (lab.count("create_seq"), lab.slots(SlotState::Stale)),
        (3, 0)
    );
    let held = lab.engine.prepare(&request(&new, &turns)).await.unwrap();
    retire_workspace("kv-withdrawn");
    drop(held);
    assert_eq!(lab.slots(SlotState::Idle), 0);
}

fn windowed_turns(system: &str) -> [[(Role, &str); 2]; 3] {
    ["first", "second", "third"].map(|text| [(Role::System, system), (Role::User, text)])
}

#[tokio::test]
async fn a_windowed_model_starts_from_checkpoints_once_they_proved_exact() {
    let lab = Lab::start(json!({"window": 64}), 3, 64.0).await;
    let system = "Rules of the house. ".repeat(30);
    let key = scope("kv-window", "ann");
    let [first, second, third] = windowed_turns(&system);
    assert_eq!(lab.ask(request(&key, &first)).await, 0);
    assert_eq!(lab.settled().await, Trust::Proven);
    let copies = lab.count("fork_seq");
    assert!(lab.ask(request(&key, &second)).await as usize >= system.len());
    assert!(lab.ask(request(&key, &third)).await as usize >= system.len());
    assert_eq!(lab.count("fork_seq"), copies + 2);
    let mut longer = third.to_vec();
    longer.extend([(Role::Assistant, DONE), (Role::User, "more")]);
    assert!(lab.ask(request(&key, &longer)).await as usize > system.len() + 100);
    assert_eq!(lab.count("rewind_seq"), 0);
}

#[tokio::test]
async fn a_model_whose_copies_answer_differently_is_never_continued_from_one() {
    let lab = Lab::start(json!({"window": 64, "drifts": true}), 3, 64.0).await;
    let system = "Rules of the house. ".repeat(30);
    let key = scope("kv-drift", "ann");
    let [first, second, third] = windowed_turns(&system);
    lab.ask(request(&key, &first)).await;
    assert_eq!(lab.settled().await, Trust::Disabled);
    let copies = lab.count("fork_seq");
    assert_eq!(lab.ask(request(&key, &second)).await, 0);
    assert_eq!(lab.ask(request(&key, &third)).await, 0);
    assert_eq!(lab.count("fork_seq"), copies);
    assert_eq!(lock(&lab.engine.pool.table).checkpoints(), 0);
}

#[tokio::test]
async fn a_model_that_turns_out_not_to_rewind_is_read_from_the_start() {
    let lab = Lab::start(json!({"fixed": true}), 2, 16.0).await;
    let key = scope("kv-fixed", "ann");
    let question = "Something to remember. ".repeat(20);
    let turns = |end: &'static str| [(Role::User, question.as_str()), (Role::User, end)];
    lab.ask(request(&key, &turns("a"))).await;
    assert_eq!(lab.ask(request(&key, &turns("b"))).await, 0);
    assert!(lab.engine.pool.append_only());
    assert_eq!(lab.ask(request(&key, &turns("c"))).await, 0);
    assert_eq!(lab.count("rewind_seq"), 1);
}

#[tokio::test]
async fn requests_wait_for_a_slot_and_a_cancelled_one_gives_it_back() {
    let lab = Lab::start(json!({"seconds": 0.2}), 1, 64.0).await;
    let ask = |who: &str| lab.ask(request(&scope("kv-wait", who), &[(Role::User, who)]));
    tokio::join!(ask("ann"), ask("bob"), ask("cas"));
    assert_eq!(lab.count("generate"), 3);
    let cancelled = tokio::time::timeout(Duration::from_millis(50), ask("dee")).await;
    assert!(cancelled.is_err());
    ask("eve").await;
    assert_eq!(lab.slots(SlotState::Idle), 1);
    let held = lab
        .engine
        .prepare(&request("", &[(Role::User, "held")]))
        .await
        .unwrap();
    let mut late = request("", &[(Role::User, "late")]);
    late.timeout_ms = 100;
    assert!(matches!(
        lab.engine.generate(late).await,
        Err(HarnessError::Timeout { .. })
    ));
    assert!(matches!(
        KvSequence::fork(&held).await,
        Err(HarnessError::Unsupported { .. })
    ));
}

#[tokio::test]
async fn a_slot_the_engine_cannot_clear_is_never_used_again() {
    let lab = Lab::start(json!({"leaks": true}), 2, 16.0).await;
    let ask = || lab.engine.generate(request("", &[(Role::User, "hi")]));
    ask().await.unwrap();
    ask().await.unwrap();
    assert!(matches!(ask().await, Err(HarnessError::Ipc { .. })));
    assert_eq!(lab.slots(SlotState::Quarantined), 2);
}

#[tokio::test]
async fn a_prompt_read_ahead_is_there_for_its_request() {
    let lab = Lab::start(json!({}), 2, 16.0).await;
    let system = "Rules of the house. ".repeat(30);
    let key = scope("kv-ahead", "ann");
    let start = [ChatMessage::text(Role::System, system.as_str())];
    let report = lab.engine.prewarm(&start, &key).await.unwrap();
    assert!(report.cached_tokens as usize > system.len());
    lab.engine.prewarm(&start, &key).await.unwrap();
    assert_eq!((lab.count("prefill"), lab.count("create_seq")), (1, 1));
    let turns = [(Role::System, system.as_str()), (Role::User, "go")];
    assert_eq!(lab.ask(request(&key, &turns)).await, report.cached_tokens);
    assert_eq!(lab.count("create_seq"), 1);
    let nobody = lab.engine.prewarm(&start, "unscoped").await.unwrap();
    assert_eq!(nobody.cached_tokens, 0);
}

#[tokio::test]
async fn going_on_in_a_warm_slot_costs_little() {
    let lab = Lab::start(json!({}), 2, 16.0).await;
    let key = scope("kv-bind", "ann");
    let question = "Something to remember. ".repeat(300);
    let turns = [(Role::User, question.as_str())];
    lab.ask(request(&key, &turns)).await;
    let tokens = lab.engine.prepare(&request(&key, &turns)).await.unwrap();
    let prompt = tokens.tokens.clone();
    drop(tokens);
    let bound = lab.engine.pool.key(&key).unwrap();
    let mut times = Vec::new();
    for _ in 0..100 {
        let start = Instant::now();
        let plan = lab.engine.plan(&prompt, Some(&bound)).unwrap();
        times.push(start.elapsed());
        assert!(matches!(plan, super::super::pool::Plan::Continue { .. }));
    }
    times.sort();
    println!("warm bind p95 {:?} for {} tokens", times[94], prompt.len());
    assert!(times[94] < Duration::from_millis(10), "{:?}", times[94]);
}
