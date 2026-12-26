use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::*;
use lattice_harness_api::model::SamplingParams;
use lattice_ipc_proto::engine::{EngineClient, EngineConstraint, EngineStopReason};
use serde_json::{json, Value};

struct ToyRuntime {
    pieces: Vec<String>,
    target: String,
    prompt_chars: usize,
    slots: BTreeMap<i32, Vec<u32>>,
    decoded: Arc<AtomicUsize>,
    window: Option<(u32, usize)>,
    oldest: BTreeMap<i32, usize>,
}

impl ToyRuntime {
    /// Keeps only the last `window` tokens plus `spare`, as sliding-window layers do.
    fn windowed(mut self, window: u32, spare: usize) -> Self {
        self.window = Some((window, spare));
        self
    }

    fn new(target: &str, prompt_chars: usize, decoded: Arc<AtomicUsize>) -> Self {
        let mut pieces = vec![String::new()];
        pieces.extend((0x20u8..0x7f).map(|b| (b as char).to_string()));
        pieces.push("\n".into());
        pieces.extend(["\"name\"", "true", "null"].map(str::to_string));
        Self {
            pieces,
            target: target.to_string(),
            prompt_chars,
            slots: BTreeMap::new(),
            decoded,
            window: None,
            oldest: BTreeMap::new(),
        }
    }

    fn rank(c: char) -> f32 {
        match c {
            '"' => 5.0,
            '}' => 4.5,
            ']' => 4.0,
            ',' => 3.0,
            '0'..='9' => 2.0,
            _ => 0.0,
        }
    }

    fn logits(&self, history: &[u32]) -> Vec<f32> {
        let text: String = history
            .iter()
            .map(|&t| self.pieces[t as usize].as_str())
            .collect();
        let produced = text.chars().count().saturating_sub(self.prompt_chars);
        let rest: String = self.target.chars().skip(produced).collect();
        self.pieces
            .iter()
            .enumerate()
            .map(|(id, piece)| {
                if id == 0 {
                    return if rest.is_empty() { 20.0 } else { -5.0 };
                }
                let first = piece.chars().next().unwrap_or(' ');
                let mut score = Self::rank(first) - 0.001 * id as f32;
                if !rest.is_empty() && rest.starts_with(piece.as_str()) {
                    score += 10.0 + piece.chars().count() as f32;
                }
                score
            })
            .collect()
    }
}

impl EngineRuntime for ToyRuntime {
    fn vocab_size(&self) -> usize {
        self.pieces.len()
    }

    fn swa_window(&self) -> u32 {
        self.window.map_or(0, |(window, _)| window)
    }

    fn tokenize(&self, text: &str, _: bool, _: bool) -> Result<Vec<u32>, String> {
        text.chars()
            .map(|c| {
                self.pieces
                    .iter()
                    .position(|p| *p == c.to_string())
                    .map(|id| id as u32)
                    .ok_or_else(|| format!("no token for {c:?}"))
            })
            .collect()
    }

    fn token_piece(&self, token: u32) -> Result<String, String> {
        self.pieces
            .get(token as usize)
            .cloned()
            .ok_or_else(|| format!("unknown token {token}"))
    }

    fn is_eog(&self, token: u32) -> bool {
        token == 0
    }

    fn decode(&mut self, slot: i32, start_pos: usize, tokens: &[u32]) -> Result<Vec<f32>, String> {
        let history = self.slots.entry(slot).or_default();
        if start_pos > history.len() {
            return Err(format!(
                "gap in slot {slot}: {start_pos} > {}",
                history.len()
            ));
        }
        history.truncate(start_pos);
        history.extend_from_slice(tokens);
        self.decoded.fetch_add(tokens.len(), Ordering::SeqCst);
        if let Some((window, spare)) = self.window {
            let oldest = history.len().saturating_sub(window as usize + spare);
            let kept = self.oldest.entry(slot).or_default();
            *kept = oldest.max(*kept);
        }
        let snapshot = history.clone();
        Ok(self.logits(&snapshot))
    }

    fn copy_slot(&mut self, src: i32, dst: i32) -> Result<(), String> {
        let history = self.slots.get(&src).cloned().unwrap_or_default();
        self.slots.insert(dst, history);
        let oldest = self.oldest.get(&src).copied().unwrap_or(0);
        self.oldest.insert(dst, oldest);
        Ok(())
    }

    fn truncate_slot(&mut self, slot: i32, len: usize) -> Result<(), String> {
        let oldest = self.oldest.get(&slot).copied().unwrap_or(0);
        if self
            .window
            .is_some_and(|(window, _)| oldest > 0 && oldest >= len.saturating_sub(window as usize))
        {
            return Err(lattice_ipc_proto::engine::REWIND_UNSUPPORTED.into());
        }
        if let Some(history) = self.slots.get_mut(&slot) {
            history.truncate(len);
        }
        Ok(())
    }

    fn clear_slot(&mut self, slot: i32) -> Result<(), String> {
        self.slots.remove(&slot);
        self.oldest.remove(&slot);
        Ok(())
    }

    fn save_slot(&mut self, path: &Path, slot: i32, tokens: &[u32]) -> Result<u64, String> {
        let raw = serde_json::to_vec(&(slot, tokens)).map_err(|err| err.to_string())?;
        fs::write(path, &raw).map_err(|err| err.to_string())?;
        Ok(raw.len() as u64)
    }

    fn restore_slot(&mut self, path: &Path, slot: i32, _: usize) -> Result<Vec<u32>, String> {
        let raw = fs::read(path).map_err(|err| err.to_string())?;
        let (_, tokens): (i32, Vec<u32>) =
            serde_json::from_slice(&raw).map_err(|err| err.to_string())?;
        self.slots.insert(slot, tokens.clone());
        Ok(tokens)
    }
}

const PROMPT: &str = "Q?";

fn toy_state(target: &str) -> (EngineState<ToyRuntime>, Arc<AtomicUsize>) {
    let decoded = Arc::new(AtomicUsize::new(0));
    let runtime = ToyRuntime::new(target, PROMPT.chars().count(), Arc::clone(&decoded));
    let mut state = EngineState::with_runtime("tok", 64, runtime, 4);
    let (reply, _) = state.handle(EngineCommand::Hello {
        version: ENGINE_PROTO_VERSION,
        token: "tok".into(),
    });
    assert!(matches!(reply, EngineReply::Ready { .. }));
    (state, decoded)
}

fn prompt_seq<R: EngineRuntime>(state: &mut EngineState<R>) -> (u64, usize) {
    let EngineReply::Tokenized { tokens } = state
        .handle(EngineCommand::Tokenize {
            text: PROMPT.into(),
            add_special: true,
            parse_special: true,
        })
        .0
    else {
        panic!("tokenize failed")
    };
    match state.handle(EngineCommand::CreateSeq { tokens }).0 {
        EngineReply::SeqCreated { seq_id, len } => (seq_id, len),
        other => panic!("unexpected {other:?}"),
    }
}

fn greedy() -> SamplingParams {
    SamplingParams {
        temperature: 0.0,
        ..SamplingParams::default()
    }
}

fn generate<R: EngineRuntime>(
    state: &mut EngineState<R>,
    seq_id: u64,
    constraint: Option<EngineConstraint>,
    stop: Vec<String>,
) -> (String, EngineStopReason) {
    match state
        .handle(EngineCommand::Generate {
            seq_id,
            sampling: greedy(),
            max_tokens: 256,
            stop,
            constraint,
        })
        .0
    {
        EngineReply::Generated {
            text, stop_reason, ..
        } => (text, stop_reason),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn unconstrained_generation_follows_the_model_and_stops_at_eog_or_stop_strings() {
    let (mut state, _) = toy_state("hello world");
    let (seq, _) = prompt_seq(&mut state);
    let (text, reason) = generate(&mut state, seq, None, Vec::new());
    assert_eq!(text, "hello world");
    assert_eq!(reason, EngineStopReason::EndOfGeneration);
    let (stopped, _) = prompt_seq(&mut state);
    let (text, reason) = generate(&mut state, stopped, None, vec![" wor".into()]);
    assert_eq!(text, "hello");
    assert_eq!(reason, EngineStopReason::StopSequence);
    let EngineReply::Detokenized { text } = state
        .handle(EngineCommand::Detokenize {
            tokens: vec![42, 71],
        })
        .0
    else {
        panic!("detokenize")
    };
    assert_eq!(text, "If");
}

#[test]
fn json_schema_constraint_masks_tokens_into_schema_valid_json() {
    let (mut state, _) = toy_state(r#"Sure! {"name": "Ada", "age": "old", "x": 1}"#);
    let (seq, _) = prompt_seq(&mut state);
    let schema = json!({
        "type": "object",
        "properties": {"age": {"type": "integer"}, "name": {"type": "string", "maxLength": 8}},
        "required": ["age", "name"]
    });
    let (text, reason) = generate(
        &mut state,
        seq,
        Some(EngineConstraint::JsonSchema { schema }),
        Vec::new(),
    );
    assert!(matches!(
        reason,
        EngineStopReason::GrammarComplete | EngineStopReason::EndOfGeneration
    ));
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|err| panic!("{err}: {text}"));
    let object = value.as_object().expect("object");
    assert_eq!(object.len(), 2, "{text}");
    assert!(object["age"].is_i64(), "{text}");
    assert!(
        object["name"]
            .as_str()
            .is_some_and(|n| n.chars().count() <= 8),
        "{text}"
    );
}

#[test]
fn gbnf_constraint_and_unconstrained_target_agree_when_target_is_valid() {
    let (mut state, _) = toy_state("maybe");
    let (seq, _) = prompt_seq(&mut state);
    let grammar = EngineConstraint::Gbnf {
        grammar: "root ::= \"yes\" | \"no\"\n".into(),
    };
    let (text, reason) = generate(&mut state, seq, Some(grammar), Vec::new());
    assert!(text == "yes" || text == "no", "{text}");
    assert_eq!(reason, EngineStopReason::GrammarComplete);

    let valid = r#"{"name": "Ada"}"#;
    let (mut state, _) = toy_state(valid);
    let (seq, _) = prompt_seq(&mut state);
    let schema =
        json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]});
    let (text, _) = generate(
        &mut state,
        seq,
        Some(EngineConstraint::JsonSchema { schema }),
        Vec::new(),
    );
    assert_eq!(text, valid);
}

#[test]
fn invalid_constraints_and_missing_runtime_fail_cleanly() {
    let (mut state, _) = toy_state("x");
    let (seq, _) = prompt_seq(&mut state);
    let reply = state
        .handle(EngineCommand::Generate {
            seq_id: seq,
            sampling: greedy(),
            max_tokens: 4,
            stop: Vec::new(),
            constraint: Some(EngineConstraint::Gbnf {
                grammar: "root ::= undefined\n".into(),
            }),
        })
        .0;
    assert!(matches!(reply, EngineReply::Error { .. }));
    let mut bare = EngineState::new("tok", 64);
    bare.handle(EngineCommand::Hello {
        version: ENGINE_PROTO_VERSION,
        token: "tok".into(),
    });
    let EngineReply::SeqCreated { seq_id, .. } =
        bare.handle(EngineCommand::CreateSeq { tokens: vec![1] }).0
    else {
        panic!("create")
    };
    let reply = bare
        .handle(EngineCommand::Generate {
            seq_id,
            sampling: greedy(),
            max_tokens: 4,
            stop: Vec::new(),
            constraint: None,
        })
        .0;
    assert_eq!(
        reply,
        EngineReply::Error {
            message: NOT_ATTACHED.into()
        }
    );
}

#[test]
fn fork_and_rewind_reuse_the_prefilled_prompt_instead_of_decoding_it_again() {
    let long_prompt_target = "ok";
    let (mut state, decoded) = toy_state(long_prompt_target);
    let (root, prompt_len) = prompt_seq(&mut state);
    let EngineReply::Sampled { .. } = state
        .handle(EngineCommand::DecodeSample {
            seq_id: root,
            sampling: greedy(),
            allowed_tokens: None,
        })
        .0
    else {
        panic!("prefill")
    };
    assert_eq!(decoded.load(Ordering::SeqCst), prompt_len);
    assert!(matches!(
        state
            .handle(EngineCommand::RewindSeq {
                seq_id: root,
                new_len: prompt_len
            })
            .0,
        EngineReply::SeqUpdated { len, .. } if len == prompt_len
    ));
    let EngineReply::SeqCreated {
        seq_id: branch,
        len,
    } = state.handle(EngineCommand::ForkSeq { source_seq: root }).0
    else {
        panic!("fork")
    };
    assert_eq!(len, prompt_len);
    let before = decoded.load(Ordering::SeqCst);
    let (text, _) = generate(&mut state, branch, None, Vec::new());
    assert_eq!(text, "ok");
    assert_eq!(decoded.load(Ordering::SeqCst) - before, 1 + text.len());
    let rewound = state
        .handle(EngineCommand::RewindSeq {
            seq_id: branch,
            new_len: prompt_len,
        })
        .0;
    assert!(matches!(rewound, EngineReply::SeqUpdated { len, .. } if len == prompt_len));
    let before = decoded.load(Ordering::SeqCst);
    let (again, _) = generate(&mut state, branch, None, Vec::new());
    assert_eq!(again, "ok");
    assert_eq!(decoded.load(Ordering::SeqCst) - before, 1 + again.len());
    let report = state.memory_report();
    assert_eq!(report.active_sequences, 2);
    assert!(report.kv_bytes > 0);
    state.handle(EngineCommand::DeleteSeq { seq_id: branch });
    assert_eq!(state.memory_report().active_sequences, 1);
}

#[test]
fn native_state_save_and_restore_round_trip_through_the_runtime() {
    let (mut state, _) = toy_state("ok");
    let (seq, _) = prompt_seq(&mut state);
    generate(&mut state, seq, None, Vec::new());
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("seq.state");
    let saved = state
        .handle(EngineCommand::SaveSeqState {
            seq_id: seq,
            path: path.clone(),
        })
        .0;
    assert!(
        matches!(saved, EngineReply::StateSaved { bytes, ref sha256 } if bytes > 0 && sha256.len() == 64)
    );
    let restored = state.handle(EngineCommand::RestoreSeqState { path }).0;
    assert!(matches!(restored, EngineReply::StateRestored { len, .. } if len > 0));
}

#[tokio::test]
async fn constrained_generation_runs_end_to_end_over_the_wire() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let runtime = ToyRuntime::new(
        r#"{"ok": "yes"}"#,
        PROMPT.chars().count(),
        Arc::new(AtomicUsize::new(0)),
    );
    let server = tokio::spawn(serve_stream_with_runtime(
        server_io,
        "wire".into(),
        64,
        runtime,
        2,
    ));
    let mut client = EngineClient::connect(client_io, "wire")
        .await
        .expect("hello");
    let EngineReply::Tokenized { tokens } = client
        .call(EngineCommand::Tokenize {
            text: PROMPT.into(),
            add_special: true,
            parse_special: false,
        })
        .await
        .expect("tokenize")
    else {
        panic!("tokenize")
    };
    let EngineReply::SeqCreated { seq_id, .. } = client
        .call(EngineCommand::CreateSeq { tokens })
        .await
        .expect("create")
    else {
        panic!("create")
    };
    let reply = client
        .call(EngineCommand::Generate {
            seq_id,
            sampling: greedy(),
            max_tokens: 64,
            stop: Vec::new(),
            constraint: Some(EngineConstraint::JsonSchema {
                schema: json!({"type": "object", "properties": {"ok": {"type": "boolean"}}, "required": ["ok"]}),
            }),
        })
        .await
        .expect("generate");
    let EngineReply::Generated { text, .. } = reply else {
        panic!("unexpected {reply:?}")
    };
    let value: Value = serde_json::from_str(&text).expect("json");
    assert!(value["ok"].is_boolean(), "{text}");
    assert_eq!(
        client.call(EngineCommand::Shutdown).await.expect("bye"),
        EngineReply::Goodbye
    );
    server.await.expect("join").expect("serve");
}

#[tokio::test]
async fn sidecar_authenticates_runs_sequences_samples_and_reports_memory() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(serve_stream(server_io, "tok-256".into(), 512));

    let mut client = EngineClient::connect(client_io, "tok-256")
        .await
        .expect("connect");
    let seq_id = match client
        .call(EngineCommand::CreateSeq {
            tokens: vec![1, 2, 3],
        })
        .await
        .expect("create")
    {
        EngineReply::SeqCreated { seq_id, len } => {
            assert_eq!(len, 3);
            seq_id
        }
        other => panic!("unexpected {other:?}"),
    };

    let sampled = client
        .call(EngineCommand::SampleNext {
            seq_id,
            logits: vec![0.1, 2.0, 9.0, 4.0],
            sampling: greedy(),
            allowed_tokens: Some(vec![0, 1, 3]),
        })
        .await
        .expect("sample");
    assert_eq!(
        sampled,
        EngineReply::Sampled {
            seq_id,
            token: 3,
            len: 4
        }
    );

    let mem = client.call(EngineCommand::MemoryReport).await.expect("mem");
    assert!(matches!(
        mem,
        EngineReply::Memory(EngineMemoryReport {
            active_sequences: 1,
            total_tokens_resident: 4,
            kv_bytes: 2048,
            ..
        })
    ));

    assert_eq!(
        client.call(EngineCommand::Shutdown).await.expect("stop"),
        EngineReply::Goodbye
    );
    server.await.expect("join").expect("serve");
}

#[tokio::test]
async fn sidecar_rejects_wrong_token() {
    let (client_io, server_io) = tokio::io::duplex(4096);
    let server = tokio::spawn(serve_stream(server_io, "good-token".into(), 512));
    let err = EngineClient::connect(client_io, "wrong-token").await;
    assert!(err.is_err());
    let _ = server.await;
}

#[tokio::test]
async fn disconnect_and_restart_leave_no_live_sequences() {
    for cycle in 0..100 {
        let (io, peer) = tokio::io::duplex(4096);
        let server = tokio::spawn(serve_stream(peer, "token".into(), 512));
        let mut client = EngineClient::connect(io, "token").await.expect("connect");
        assert!(matches!(
            client
                .call(EngineCommand::MemoryReport)
                .await
                .expect("memory"),
            EngineReply::Memory(EngineMemoryReport {
                active_sequences: 0,
                kv_bytes: 0,
                ..
            })
        ));
        let EngineReply::SeqCreated { seq_id, .. } = client
            .call(EngineCommand::CreateSeq { tokens: vec![1, 2] })
            .await
            .expect("sequence")
        else {
            panic!("missing sequence")
        };
        if cycle % 2 == 0 {
            client
                .call(EngineCommand::DeleteSeq { seq_id })
                .await
                .expect("delete");
            assert!(matches!(
                client
                    .call(EngineCommand::MemoryReport)
                    .await
                    .expect("memory"),
                EngineReply::Memory(EngineMemoryReport {
                    active_sequences: 0,
                    kv_bytes: 0,
                    ..
                })
            ));
        }
        drop(client);
        tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .expect("shutdown")
            .expect("join")
            .expect("serve");
    }
}

#[tokio::test]
async fn truncated_frame_and_wrong_peer_version_are_rejected() {
    for frame in [vec![1], vec![1, 0, 0, 0], vec![1, 0, 0, 0, b'{']] {
        assert!(read_engine_frame::<_, EngineReply>(&mut frame.as_slice())
            .await
            .is_err());
    }
    let (io, mut peer) = tokio::io::duplex(4096);
    write_engine_frame(
        &mut peer,
        &EngineReply::Ready {
            version: ENGINE_PROTO_VERSION + 1,
        },
    )
    .await
    .expect("reply");
    assert!(EngineClient::connect(io, "token").await.is_err());
}

#[test]
fn forking_fresh_prompt_evaluates_it_once_for_all_branches() {
    let (mut state, decoded) = toy_state("ok");
    let (source_seq, len) = prompt_seq(&mut state);
    for _ in 0..3 {
        let EngineReply::SeqCreated { seq_id, .. } =
            state.handle(EngineCommand::ForkSeq { source_seq }).0
        else {
            panic!("fork")
        };
        assert_eq!(generate(&mut state, seq_id, None, vec![]).0, "ok");
        state.handle(EngineCommand::DeleteSeq { seq_id });
    }
    assert_eq!(decoded.load(Ordering::SeqCst), len + 3 * 2);
}

fn create<R: EngineRuntime>(state: &mut EngineState<R>, text: &str) -> (u64, usize) {
    let EngineReply::Tokenized { tokens } = state
        .handle(EngineCommand::Tokenize {
            text: text.into(),
            add_special: true,
            parse_special: true,
        })
        .0
    else {
        panic!("tokenize")
    };
    match state.handle(EngineCommand::CreateSeq { tokens }).0 {
        EngineReply::SeqCreated { seq_id, len } => (seq_id, len),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn a_refused_rewind_leaves_the_sequence_usable() {
    let decoded = Arc::new(AtomicUsize::new(0));
    let runtime = ToyRuntime::new("ok", 40, Arc::clone(&decoded)).windowed(8, 4);
    let mut state = EngineState::with_runtime("tok", 64, runtime, 4);
    state.handle(EngineCommand::Hello {
        version: ENGINE_PROTO_VERSION,
        token: "tok".into(),
    });
    assert_eq!(state.memory_report().swa_window, 8);
    let (seq_id, len) = create(&mut state, &"p".repeat(40));
    assert_eq!(
        state.handle(EngineCommand::Prefill { seq_id }).0,
        EngineReply::SeqUpdated { seq_id, len }
    );
    assert_eq!(
        state
            .handle(EngineCommand::RewindSeq {
                seq_id,
                new_len: 20
            })
            .0,
        EngineReply::Error {
            message: lattice_ipc_proto::engine::REWIND_UNSUPPORTED.into()
        }
    );
    assert_eq!(state.memory_report().total_tokens_resident, len);
    let before = decoded.load(Ordering::SeqCst);
    assert_eq!(generate(&mut state, seq_id, None, vec![]).0, "ok");
    assert_eq!(decoded.load(Ordering::SeqCst) - before, 2);
    let back = state
        .handle(EngineCommand::RewindSeq {
            seq_id,
            new_len: len,
        })
        .0;
    assert_eq!(back, EngineReply::SeqUpdated { seq_id, len });
    assert_eq!(generate(&mut state, seq_id, None, vec![]).0, "ok");
}

#[test]
fn a_prefilled_sequence_answers_as_a_cold_one_and_evaluates_only_what_is_new() {
    let (mut state, decoded) = toy_state("ok");
    let (seq_id, len) = prompt_seq(&mut state);
    state.handle(EngineCommand::Prefill { seq_id });
    state.handle(EngineCommand::Prefill { seq_id });
    assert_eq!(decoded.load(Ordering::SeqCst), len);
    assert_eq!(generate(&mut state, seq_id, None, vec![]).0, "ok");
    assert_eq!(decoded.load(Ordering::SeqCst), len + 2);
}
