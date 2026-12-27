use std::path::Path;
use std::sync::Arc;

use lattice_backends::runtime::mlx::MlxClient;
use lattice_backends::runtime::servers::HostFacts;
use lattice_backends::runtime::{ModelRuntime, RuntimeConfig};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};

pub fn runtime(home: &Path, base: &str) -> ModelRuntime {
    let binary = if cfg!(windows) {
        "ollama.exe"
    } else {
        "ollama"
    };
    std::fs::write(home.join(binary), []).unwrap();
    let path = home.to_string_lossy().into_owned();
    let base = base.to_owned();
    let config = RuntimeConfig {
        home: home.into(),
        scratch_dir: home.join("scratch"),
        env: Arc::new(move |key| match key {
            "PATH" => Some(path.clone()),
            "OLLAMA_BASE_URL" => Some(base.clone()),
            _ => None,
        }),
        host: HostFacts {
            os: "macos",
            arch: "aarch64",
            ram_gb: 32.0,
            available_ram_gb: None,
        },
        mlx_ready: Arc::new(|| false),
        user_keys: None,
    };
    let client = HttpClientSpec::new(HttpPurpose::LocalService)
        .bypass_proxy()
        .build()
        .unwrap();
    let mlx = MlxClient::new(client.clone(), Arc::new(|| None), "token");
    ModelRuntime::new(config, client, mlx)
}
