#[cfg(feature = "native-llama")]
mod native_tests {
    use std::path::PathBuf;
    use std::process::Command;

    use lattice_engine::ffi_backend::{NativeLlamaEngine, NativeLlamaSession};
    use lattice_engine::sidecar::serve_stream_with_native;
    use lattice_engine::sys::{LlamaContextConfig, LlamaModelConfig};
    use lattice_harness_api::model::SamplingParams;
    use lattice_ipc_proto::engine::{EngineClient, EngineCommand, EngineReply};

    fn assets_required() -> bool {
        std::env::var_os("LATTICEAI_REQUIRE_NATIVE_PARITY").is_some_and(|value| value == "1")
    }

    fn local_test_gguf() -> Option<PathBuf> {
        let path = std::env::var_os("LATTICEAI_ENGINE_TEST_GGUF")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../output/perf-assets/unsloth-Qwen3.5-0.8B-GGUF/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf")
            });
        if path.is_file() {
            return Some(path);
        }
        assert!(
            !assets_required(),
            "LATTICEAI_REQUIRE_NATIVE_PARITY=1 but the test GGUF is missing: {}",
            path.display()
        );
        None
    }

    fn cpu_context_config() -> LlamaContextConfig {
        LlamaContextConfig {
            n_ctx: 1024,
            n_batch: 128,
            n_ubatch: 128,
            n_seq_max: 4,
            n_threads: 4,
            n_threads_batch: 4,
            offload_kqv: false,
            op_offload: false,
        }
    }

    #[test]
    fn native_llama_loads_tokenizes_decodes_forks_and_roundtrips_state() {
        assert!(NativeLlamaEngine::is_available());
        let engine = NativeLlamaEngine::init().expect("init llama runtime");
        let Some(model_path) = local_test_gguf() else {
            return;
        };
        let model = engine
            .load_model(&model_path, LlamaModelConfig::default())
            .expect("load 0.8B GGUF on CPU");
        assert!(model.vocab_size() > 1000);

        let tokens = model
            .tokenize("The capital of France is", true, false)
            .expect("tokenize prompt");
        assert!(!tokens.is_empty());

        let mut session =
            NativeLlamaSession::open(&model, cpu_context_config()).expect("open context");
        let greedy = SamplingParams {
            temperature: 0.0,
            ..SamplingParams::default()
        };
        let next_a = session
            .prefill_and_sample(0, 0, &tokens, greedy.clone(), None)
            .expect("prefill seq 0");

        session.fork_sequence(0, 1).expect("fork seq 0 -> 1");
        let next_forked = session
            .prefill_and_sample(
                1,
                i32::try_from(tokens.len()).expect("len fits i32"),
                &[i32::try_from(next_a).expect("token fits i32")],
                greedy.clone(),
                None,
            )
            .expect("decode forked seq 1");

        let tmp = tempfile::tempdir().expect("tempdir");
        let state_path = tmp.path().join("seq0.state");
        let saved_bytes = session
            .save_state(&state_path, 0, &tokens)
            .expect("save seq 0 state");
        assert!(saved_bytes > 0);

        assert!(session.delete_sequence(0).expect("delete seq 0"));
        assert!(session.delete_sequence(1).expect("delete seq 1"));

        let (loaded_bytes, restored_tokens) = session
            .restore_state(&state_path, 2, tokens.len() + 16)
            .expect("restore seq 2 state");
        assert!(loaded_bytes > 0);
        assert_eq!(restored_tokens, tokens);

        let next_restored = session
            .prefill_and_sample(
                2,
                i32::try_from(tokens.len()).expect("len fits i32"),
                &[i32::try_from(next_a).expect("token fits i32")],
                greedy,
                None,
            )
            .expect("decode restored seq 2");
        assert_eq!(next_restored, next_forked);
    }

    #[tokio::test]
    async fn sidecar_duplex_serves_real_model_tokenize_decode_fork_and_state_restore() {
        let engine = NativeLlamaEngine::init().expect("init llama runtime");
        let Some(model_path) = local_test_gguf() else {
            return;
        };
        let model = engine
            .load_model(&model_path, LlamaModelConfig::default())
            .expect("load 0.8B GGUF on CPU");
        let session = NativeLlamaSession::open(&model, cpu_context_config()).expect("open");

        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let server_fut =
            serve_stream_with_native(server_io, "sidecar-secret".into(), 512, &model, session, 4);

        let client_fut = async move {
            let mut client = EngineClient::connect(client_io, "sidecar-secret")
                .await
                .expect("connect");

            let tokens = match client
                .call(EngineCommand::Tokenize {
                    text: "The capital of France is".into(),
                    add_special: true,
                    parse_special: false,
                })
                .await
                .expect("tokenize")
            {
                EngineReply::Tokenized { tokens } => tokens,
                other => panic!("unexpected tokenize reply: {other:?}"),
            };
            assert!(!tokens.is_empty());

            let seq0 = match client
                .call(EngineCommand::CreateSeq {
                    tokens: tokens.clone(),
                })
                .await
                .expect("create seq0")
            {
                EngineReply::SeqCreated { seq_id, len } => {
                    assert_eq!(len, tokens.len());
                    seq_id
                }
                other => panic!("unexpected create reply: {other:?}"),
            };

            let greedy = SamplingParams {
                temperature: 0.0,
                ..SamplingParams::default()
            };
            let tok0 = match client
                .call(EngineCommand::DecodeSample {
                    seq_id: seq0,
                    sampling: greedy.clone(),
                    allowed_tokens: None,
                })
                .await
                .expect("decode seq0")
            {
                EngineReply::Sampled { token, len, .. } => {
                    assert_eq!(len, tokens.len() + 1);
                    token
                }
                other => panic!("unexpected sample reply: {other:?}"),
            };

            let seq1 = match client
                .call(EngineCommand::ForkSeq { source_seq: seq0 })
                .await
                .expect("fork seq0")
            {
                EngineReply::SeqCreated { seq_id, .. } => seq_id,
                other => panic!("unexpected fork reply: {other:?}"),
            };

            let tok1_forked = match client
                .call(EngineCommand::DecodeSample {
                    seq_id: seq1,
                    sampling: greedy.clone(),
                    allowed_tokens: None,
                })
                .await
                .expect("decode forked seq1")
            {
                EngineReply::Sampled { token, .. } => token,
                other => panic!("unexpected forked sample reply: {other:?}"),
            };

            let tmp = tempfile::tempdir().expect("tempdir");
            let state_path = tmp.path().join("sidecar-seq0.state");
            match client
                .call(EngineCommand::SaveSeqState {
                    seq_id: seq0,
                    path: state_path.clone(),
                })
                .await
                .expect("save state")
            {
                EngineReply::StateSaved { bytes, sha256 } => {
                    assert!(bytes > 0);
                    assert_eq!(sha256.len(), 64);
                }
                other => panic!("unexpected save reply: {other:?}"),
            }

            assert_eq!(
                client
                    .call(EngineCommand::DeleteSeq { seq_id: seq0 })
                    .await
                    .expect("del seq0"),
                EngineReply::Deleted { seq_id: seq0 }
            );
            assert_eq!(
                client
                    .call(EngineCommand::DeleteSeq { seq_id: seq1 })
                    .await
                    .expect("del seq1"),
                EngineReply::Deleted { seq_id: seq1 }
            );

            let restored_seq = match client
                .call(EngineCommand::RestoreSeqState { path: state_path })
                .await
                .expect("restore state")
            {
                EngineReply::StateRestored { seq_id, len } => {
                    assert_eq!(len, tokens.len());
                    seq_id
                }
                other => panic!("unexpected restore reply: {other:?}"),
            };
            assert!(matches!(
                client
                    .call(EngineCommand::AppendTokens {
                        seq_id: restored_seq,
                        tokens: vec![tok0],
                    })
                    .await
                    .expect("append tok0"),
                EngineReply::SeqUpdated { .. }
            ));
            let tok1_restored = match client
                .call(EngineCommand::DecodeSample {
                    seq_id: restored_seq,
                    sampling: greedy,
                    allowed_tokens: None,
                })
                .await
                .expect("decode restored")
            {
                EngineReply::Sampled { token, .. } => token,
                other => panic!("unexpected restored sample reply: {other:?}"),
            };
            assert_eq!(tok1_restored, tok1_forked);

            assert_eq!(
                client.call(EngineCommand::Shutdown).await.expect("stop"),
                EngineReply::Goodbye
            );
        };

        let (server_res, ()) = tokio::join!(server_fut, client_fut);
        server_res.expect("serve_stream_with_native");
    }

    #[test]
    fn native_llama_matches_pinned_llama_completion_greedy_output() {
        let llama_completion = std::env::var_os("LATTICEAI_LLAMA_COMPLETION")
            .map(PathBuf::from)
            .into_iter()
            .chain(
                [
                    "/opt/homebrew/opt/llama.cpp/bin/llama-completion",
                    "/usr/local/opt/llama.cpp/bin/llama-completion",
                    "/opt/homebrew/Cellar/llama.cpp/1.1.1/bin/llama-completion",
                    "/opt/homebrew/Cellar/llama.cpp/9270/bin/llama-completion",
                ]
                .into_iter()
                .map(PathBuf::from),
            )
            .find(|path| path.is_file());
        let Some(llama_completion) = llama_completion else {
            assert!(
                !assets_required(),
                "LATTICEAI_REQUIRE_NATIVE_PARITY=1 but no llama-completion reference binary was found"
            );
            return;
        };
        let Some(model_path) = local_test_gguf() else {
            return;
        };
        let prompt = "The capital of France is";
        let n_predict = 6usize;
        let output = Command::new(&llama_completion)
            .args([
                "-m",
                model_path.to_str().expect("utf8 path"),
                "-ngl",
                "0",
                "-dev",
                "none",
                "-no-cnv",
                "--no-warmup",
                "--temp",
                "0",
                "--seed",
                "42",
                "-c",
                "1024",
                "-t",
                "4",
                "-n",
                "6",
                "--no-display-prompt",
                "-p",
                prompt,
            ])
            .output()
            .expect("run pinned llama-completion");
        assert!(
            output.status.success(),
            "llama-completion failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let reference_text = String::from_utf8_lossy(&output.stdout).into_owned();

        let engine = NativeLlamaEngine::init().expect("init llama runtime");
        let model = engine
            .load_model(&model_path, LlamaModelConfig::default())
            .expect("load 0.8B GGUF");
        let mut session =
            NativeLlamaSession::open(&model, cpu_context_config()).expect("open context");
        let tokens = model.tokenize(prompt, true, false).expect("tokenize");
        let greedy = SamplingParams {
            temperature: 0.0,
            seed: Some(42),
            ..SamplingParams::default()
        };

        let mut generated = String::new();
        let mut pos = i32::try_from(tokens.len()).expect("len fits i32");
        let mut next = session
            .prefill_and_sample(0, 0, &tokens, greedy.clone(), None)
            .expect("prefill");
        for step in 0..n_predict {
            let piece = model
                .token_to_piece(i32::try_from(next).expect("tok fits i32"), false)
                .expect("token_to_piece");
            generated.push_str(&piece);
            if step + 1 < n_predict {
                next = session
                    .prefill_and_sample(
                        0,
                        pos,
                        &[i32::try_from(next).expect("tok fits i32")],
                        greedy.clone(),
                        None,
                    )
                    .expect("decode step");
                pos += 1;
            }
        }
        assert_eq!(generated, reference_text.trim_end_matches('\n'));
    }
}
