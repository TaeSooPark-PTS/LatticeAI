use std::env;
use std::path::PathBuf;

use lattice_engine::ffi_backend::{NativeLlamaEngine, NativeLlamaSession};
use lattice_engine::sidecar::{serve_stream, serve_stream_with_native};
use lattice_engine::sys::{LlamaContextConfig, LlamaModelConfig};
use lattice_ipc_proto::engine::ENGINE_KV_TOKEN_BYTES_ENV;

#[tokio::main]
async fn main() {
    let token = env::var("LATTICEAI_ENGINE_TOKEN").unwrap_or_default();
    let socket = env::var("LATTICEAI_ENGINE_SOCKET").map(PathBuf::from).ok();
    let model_path = env::var("LATTICEAI_ENGINE_MODEL").map(PathBuf::from).ok();
    if token.is_empty() {
        eprintln!("LATTICEAI_ENGINE_TOKEN is required");
        std::process::exit(2);
    }
    #[cfg(unix)]
    if let Some(path) = socket {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&path);
        let loaded_model = model_path.and_then(|gguf| {
            if !NativeLlamaEngine::is_available() {
                return None;
            }
            let engine = NativeLlamaEngine::init().ok()?;
            let n_gpu_layers = env::var("LATTICEAI_ENGINE_GPU_LAYERS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            engine
                .load_model(
                    &gguf,
                    LlamaModelConfig {
                        n_gpu_layers,
                        use_mmap: true,
                        use_mlock: false,
                    },
                )
                .ok()
        });
        let n_ctx = env::var("LATTICEAI_ENGINE_CTX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2048);
        let n_seq_max = env::var("LATTICEAI_ENGINE_MAX_SEQS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4);
        let n_threads = env::var("LATTICEAI_ENGINE_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4);
        let cpu_only = env::var("LATTICEAI_ENGINE_GPU_LAYERS")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(0)
            == 0;
        let bytes_per_token = env::var(ENGINE_KV_TOKEN_BYTES_ENV)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1024);
        match tokio::net::UnixListener::bind(&path) {
            Ok(listener) => {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &path,
                    std::fs::Permissions::from_mode(lattice_ipc_proto::SOCKET_MODE),
                );
                while let Ok((stream, _)) = listener.accept().await {
                    if let Some(model) = loaded_model.as_ref() {
                        let ctx_cfg = LlamaContextConfig {
                            n_ctx,
                            n_batch: 512,
                            n_ubatch: 512,
                            n_seq_max,
                            n_threads,
                            n_threads_batch: n_threads,
                            offload_kqv: !cpu_only,
                            op_offload: !cpu_only,
                        };
                        if let Ok(session) = NativeLlamaSession::open(model, ctx_cfg) {
                            let _ = serve_stream_with_native(
                                stream,
                                token.clone(),
                                bytes_per_token,
                                model,
                                session,
                                n_seq_max,
                            )
                            .await;
                            if env::var_os("LATTICEAI_ENGINE_SINGLE_CLIENT").is_some() {
                                break;
                            }
                            continue;
                        }
                    }
                    let _ = serve_stream(stream, token.clone(), bytes_per_token).await;
                    if env::var_os("LATTICEAI_ENGINE_SINGLE_CLIENT").is_some() {
                        break;
                    }
                }
            }
            Err(err) => {
                eprintln!("failed to bind {}: {err}", path.display());
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (socket, model_path);
}
