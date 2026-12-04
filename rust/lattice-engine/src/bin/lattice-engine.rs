use std::env;
use std::path::PathBuf;

use lattice_engine::sidecar::serve_stream;

#[tokio::main]
async fn main() {
    let token = env::var("LATTICEAI_ENGINE_TOKEN").unwrap_or_default();
    let socket = env::var("LATTICEAI_ENGINE_SOCKET").map(PathBuf::from).ok();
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
        match tokio::net::UnixListener::bind(&path) {
            Ok(listener) => {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &path,
                    std::fs::Permissions::from_mode(lattice_ipc_proto::SOCKET_MODE),
                );
                while let Ok((stream, _)) = listener.accept().await {
                    let _ = serve_stream(stream, token.clone(), 1024).await;
                }
            }
            Err(err) => {
                eprintln!("failed to bind {}: {err}", path.display());
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = socket;
}
