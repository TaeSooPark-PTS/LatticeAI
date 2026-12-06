#[cfg(feature = "native-llama")]
mod native_tests {
    use std::path::PathBuf;

    use lattice_engine::ffi_backend::{NativeLlamaEngine, NativeLlamaSession};
    use lattice_engine_sys::{LlamaContextConfig, LlamaModelConfig};
    use lattice_harness_api::model::SamplingParams;

    fn local_test_gguf() -> Option<PathBuf> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../output/perf-assets/unsloth-Qwen3.5-0.8B-GGUF/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf");
        path.is_file().then_some(path)
    }

    #[test]
    fn native_llama_loads_tokenizes_decodes_forks_and_roundtrips_state() {
        assert!(NativeLlamaEngine::is_available());
        let engine = NativeLlamaEngine::init().expect("init llama runtime");
        let Some(model_path) = local_test_gguf() else {
            return;
        };
        let model = engine
            .load_model(
                &model_path,
                LlamaModelConfig {
                    n_gpu_layers: 0,
                    use_mmap: true,
                    use_mlock: false,
                },
            )
            .expect("load 0.8B GGUF on CPU");
        assert!(model.vocab_size() > 1000);

        let tokens = model
            .tokenize("The capital of France is", true, false)
            .expect("tokenize prompt");
        assert!(!tokens.is_empty());

        let mut session = NativeLlamaSession::open(
            &model,
            LlamaContextConfig {
                n_ctx: 1024,
                n_batch: 128,
                n_ubatch: 128,
                n_seq_max: 4,
                n_threads: 4,
                n_threads_batch: 4,
                offload_kqv: false,
                op_offload: false,
            },
        )
        .expect("open context");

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
}
