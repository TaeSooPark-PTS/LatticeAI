#![cfg(unix)]

use std::time::Duration;

use lattice_engine::protocol::{EngineCommand, EngineReply};
use lattice_engine::sidecar::EngineClient;
use tokio::net::UnixStream;
use tokio::process::Command;

#[tokio::test]
async fn cancel_and_reap_one_hundred_engine_processes() {
    let root = tempfile::tempdir().expect("private socket directory");
    for round in 0..100 {
        let path = root.path().join(format!("{round}.sock"));
        let mut child = Command::new(env!("CARGO_BIN_EXE_lattice-engine"))
            .kill_on_drop(true)
            .env_remove("LATTICEAI_ENGINE_MODEL")
            .env("TOKIO_WORKER_THREADS", "1")
            .env("LATTICEAI_ENGINE_TOKEN", "soak-test")
            .env("LATTICEAI_ENGINE_SOCKET", &path)
            .spawn()
            .expect("start engine");
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if child.try_wait().expect("inspect process").is_some() {
                    return false;
                }
                if let Ok(stream) = UnixStream::connect(&path).await {
                    let Ok(mut client) = EngineClient::connect(stream, "soak-test").await else {
                        return false;
                    };
                    return matches!(
                        client
                            .call(EngineCommand::CreateSeq {
                                tokens: vec![1, 2, 3]
                            })
                            .await,
                        Ok(EngineReply::SeqCreated { .. })
                    );
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        if child.try_wait().expect("inspect process").is_none() {
            child.kill().await.expect("terminate and reap");
        }
        assert!(child.id().is_none());
        assert!(matches!(result, Ok(true)), "engine failed on round {round}");
    }
}
