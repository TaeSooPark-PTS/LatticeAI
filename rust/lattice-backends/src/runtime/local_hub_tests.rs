use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::routing::post;
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::super::discovery::{DiscoverySettings, DiscoverySettingsPatch, MODEL_DIRS_ENV};
use super::super::load::LoadRequest;
use super::super::mlx::MlxClient;
use super::super::providers::Endpoint;
use super::super::registry::LoadedModel;
use super::super::servers::HostFacts;
use super::super::{ModelRuntime, RuntimeConfig, SharedEnv};

fn runtime_with(env: BTreeMap<&'static str, String>, home: &std::path::Path) -> ModelRuntime {
    let env: SharedEnv = Arc::new(move |key: &str| env.get(key).cloned());
    let config = RuntimeConfig {
        home: home.to_path_buf(),
        scratch_dir: home.join(".ltcai").join("scratch"),
        env,
        host: HostFacts {
            os: "macos",
            arch: "aarch64",
            ram_gb: 32.0,
            available_ram_gb: Some(24.0),
        },
        mlx_ready: Arc::new(|| true),
        user_keys: None,
    };
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
    let mlx = MlxClient::new(client.clone(), Arc::new(|| None), "token");
    ModelRuntime::new(config, client, mlx)
}

fn create_mlx_fixture(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).expect("mkdir");
    std::fs::write(
        dir.join("config.json"),
        r#"{"model_type":"llama","hidden_size":256,"num_hidden_layers":2,"num_attention_heads":4,"num_key_value_heads":2,"max_position_embeddings":4096}"#,
    )
    .expect("config");
    let header = br#"{"w":{"dtype":"F16","shape":[2,2],"data_offsets":[0,8]}}"#;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(header.len() as u64).to_le_bytes());
    bytes.extend_from_slice(header);
    bytes.extend_from_slice(&[0u8; 8]);
    std::fs::write(dir.join("model.safetensors"), bytes).expect("safetensors");
}

#[tokio::test]
async fn load_by_path_allows_configured_external_dir_without_copying_and_rejects_outside() {
    let home = tempfile::tempdir().expect("home");
    let custom = tempfile::tempdir().expect("custom");
    let outside = tempfile::tempdir().expect("outside");

    let allowed_model = custom.path().join("ext-mlx");
    create_mlx_fixture(&allowed_model);
    let outside_model = outside.path().join("forbidden-mlx");
    create_mlx_fixture(&outside_model);

    let mut env = BTreeMap::new();
    env.insert(MODEL_DIRS_ENV, custom.path().to_string_lossy().into_owned());
    let mut runtime = runtime_with(env, home.path());

    let app = axum::Router::new()
        .route(
            "/mlx/load",
            post(|| async { axum::Json(json!({"loader_kind": "mlx_lm"})) }),
        )
        .route("/mlx/unload", post(|| async { axum::Json(json!({})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    runtime.mlx = MlxClient::new(
        runtime.client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );

    let refused = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{}", outside_model.display()),
                engine: Some("local_mlx".into()),
                local_path: Some(outside_model.display().to_string()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect_err("outside path must be rejected");
    assert_eq!(refused.status, 403);

    let loaded = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{}", allowed_model.display()),
                engine: Some("local_mlx".into()),
                local_path: Some(allowed_model.display().to_string()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("allowed external model should load");
    assert_eq!(loaded["status"], "ok");
    assert_eq!(loaded["is_loaded"], true);
    assert!(loaded["memory"].is_object());
    assert!(!home.path().join(".ltcai").join("hf-models").exists());

    let unloaded = runtime
        .unload(&format!("local_mlx:{}", allowed_model.display()))
        .await;
    assert_eq!(unloaded["status"], "ok");
    assert_eq!(unloaded["is_loaded"], false);
    assert_eq!(unloaded["process_released"], true);
    assert_eq!(unloaded["loaded"], json!([]));
    assert!(unloaded["current"].is_null());
    assert!(unloaded["memory"].is_object());

    server.abort();
}

#[tokio::test]
async fn loading_model_b_preempts_in_flight_load_a_and_serializes_cleanly() {
    let home = tempfile::tempdir().expect("home");
    let custom = tempfile::tempdir().expect("custom");
    let model_a = custom.path().join("model-a");
    let model_b = custom.path().join("model-b");
    create_mlx_fixture(&model_a);
    create_mlx_fixture(&model_b);

    let mut env = BTreeMap::new();
    env.insert(MODEL_DIRS_ENV, custom.path().to_string_lossy().into_owned());
    let mut runtime = runtime_with(env, home.path());

    let started_a = Arc::new(Notify::new());
    let started_a_srv = Arc::clone(&started_a);
    let release_a = Arc::new(Notify::new());
    let release_a_srv = Arc::clone(&release_a);
    let unloads = Arc::new(AtomicUsize::new(0));
    let unloads_srv = Arc::clone(&unloads);
    let model_a_str = model_a.display().to_string();

    let app = axum::Router::new()
        .route(
            "/mlx/load",
            post(move |axum::Json(body): axum::Json<Value>| {
                let started_a = Arc::clone(&started_a_srv);
                let release_a = Arc::clone(&release_a_srv);
                let model_a_str = model_a_str.clone();
                async move {
                    let path = body["path"].as_str().unwrap_or_default().to_string();
                    if path.ends_with("model-a") || path == model_a_str {
                        started_a.notify_one();
                        release_a.notified().await;
                    }
                    axum::Json(json!({"loader_kind": "mlx_lm"}))
                }
            }),
        )
        .route(
            "/mlx/unload",
            post(move || {
                unloads_srv.fetch_add(1, Ordering::SeqCst);
                async { axum::Json(json!({})) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    runtime.mlx = MlxClient::new(
        runtime.client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );
    let runtime = Arc::new(runtime);

    let rt_a = Arc::clone(&runtime);
    let path_a = model_a.display().to_string();
    let task_a = tokio::spawn(async move {
        rt_a.prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{path_a}"),
                engine: Some("local_mlx".into()),
                local_path: Some(path_a),
                ..LoadRequest::default()
            },
            None,
        )
        .await
    });

    started_a.notified().await;

    let rt_b = Arc::clone(&runtime);
    let path_b = model_b.display().to_string();
    let res_b = rt_b
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{path_b}"),
                engine: Some("local_mlx".into()),
                local_path: Some(path_b.clone()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("model B should succeed after preempting A");
    assert_eq!(res_b["status"], "ok");

    release_a.notify_waiters();
    let res_a = task_a.await.expect("join a");
    assert_eq!(res_a.expect_err("model A must be cancelled").status, 499);
    assert_eq!(runtime.current_model().as_deref(), Some(path_b.as_str()));
    assert!(unloads.load(Ordering::SeqCst) >= 1);

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn double_unload_is_serialized_and_cross_engine_swap_reaps_llamacpp_process() {
    let home = tempfile::tempdir().expect("home");
    let custom = tempfile::tempdir().expect("custom");
    let mlx_dir = custom.path().join("swap-mlx");
    create_mlx_fixture(&mlx_dir);

    let mut env = BTreeMap::new();
    env.insert(MODEL_DIRS_ENV, custom.path().to_string_lossy().into_owned());
    let mut runtime = runtime_with(env, home.path());

    let app = axum::Router::new()
        .route(
            "/mlx/load",
            post(|| async { axum::Json(json!({"loader_kind": "mlx_lm"})) }),
        )
        .route("/mlx/unload", post(|| async { axum::Json(json!({})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    runtime.mlx = MlxClient::new(
        runtime.client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );
    let runtime = Arc::new(runtime);

    runtime
        .servers()
        .spawn(
            "llamacpp",
            std::path::Path::new("/bin/sleep"),
            &["30".into()],
            &[],
        )
        .await
        .expect("spawn sleep");
    assert!(runtime.servers().running("llamacpp").await.is_some());
    runtime.registry().insert(
        "llamacpp:old::global",
        LoadedModel::Remote {
            provider: "llamacpp".into(),
            model: "old".into(),
            endpoint: Endpoint {
                provider: "llamacpp".into(),
                base_url: "http://127.0.0.1:1/v1".into(),
                api_key: None,
                local_server: true,
            },
        },
    );

    let mlx_path = mlx_dir.display().to_string();
    let budget = runtime.local_memory_budget_bytes().await;
    runtime.set_resident_memory_bytes("llamacpp:old::global", "llamacpp", budget);
    let swap = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{mlx_path}"),
                engine: Some("local_mlx".into()),
                local_path: Some(mlx_path.clone()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("swap to mlx on budget overflow");
    assert_eq!(swap["evicted"], json!(["llamacpp:old"]));
    assert!(runtime.servers().running("llamacpp").await.is_none());
    assert_eq!(runtime.current_model().as_deref(), Some(mlx_path.as_str()));

    let rt1 = Arc::clone(&runtime);
    let rt2 = Arc::clone(&runtime);
    let id1 = mlx_path.clone();
    let id2 = mlx_path.clone();
    let (r1, r2) = tokio::join!(async move { rt1.unload(&id1).await }, async move {
        tokio::time::sleep(Duration::from_millis(2)).await;
        rt2.unload(&id2).await
    });
    assert_eq!(r1["status"], "ok");
    assert_eq!(r2["status"], "ok");
    assert_eq!(r1["is_loaded"], false);
    assert_eq!(r2["is_loaded"], false);
    let released_count =
        usize::from(r1["process_released"] == true) + usize::from(r2["process_released"] == true);
    assert_eq!(released_count, 1);
    assert!(runtime.current_model().is_none());

    let updated = runtime
        .update_discovery_settings(DiscoverySettingsPatch {
            add_dir: Some(custom.path().to_string_lossy().into_owned()),
            include_downloads: Some(false),
            ..DiscoverySettingsPatch::default()
        })
        .await
        .expect("settings update");
    assert_eq!(updated["status"], "ok");
    let reloaded = DiscoverySettings::load(&runtime.data_dir(), home.path());
    assert_eq!(reloaded.custom_dirs.len(), 1);
    assert!(!reloaded.include_downloads);

    server.abort();
}

#[tokio::test]
async fn multiple_small_models_stay_resident_within_budget_and_lru_evicts_on_overflow() {
    let home = tempfile::tempdir().expect("home");
    let custom = tempfile::tempdir().expect("custom");
    let model_a = custom.path().join("small-a");
    let model_b = custom.path().join("small-b");
    let model_c = custom.path().join("small-c");
    create_mlx_fixture(&model_a);
    create_mlx_fixture(&model_b);
    create_mlx_fixture(&model_c);

    let mut env = BTreeMap::new();
    env.insert(MODEL_DIRS_ENV, custom.path().to_string_lossy().into_owned());
    let mut runtime = runtime_with(env, home.path());

    let unloads = Arc::new(AtomicUsize::new(0));
    let unloads_srv = Arc::clone(&unloads);
    let app = axum::Router::new()
        .route(
            "/mlx/load",
            post(|| async { axum::Json(json!({"loader_kind": "mlx_lm"})) }),
        )
        .route(
            "/mlx/unload",
            post(move || {
                unloads_srv.fetch_add(1, Ordering::SeqCst);
                async { axum::Json(json!({})) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    runtime.mlx = MlxClient::new(
        runtime.client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );

    let path_a = model_a.display().to_string();
    let path_b = model_b.display().to_string();
    let path_c = model_c.display().to_string();

    let res_a = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{path_a}"),
                engine: Some("local_mlx".into()),
                local_path: Some(path_a.clone()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("load A");
    assert_eq!(res_a["evicted"], json!([]));
    assert_eq!(res_a["loaded"].as_array().map(Vec::len), Some(1));

    tokio::time::sleep(Duration::from_millis(5)).await;

    let res_b = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{path_b}"),
                engine: Some("local_mlx".into()),
                local_path: Some(path_b.clone()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("load B alongside A");
    assert_eq!(res_b["evicted"], json!([]));
    assert_eq!(res_b["loaded"].as_array().map(Vec::len), Some(2));
    assert_eq!(unloads.load(Ordering::SeqCst), 0);

    let mem = &res_b["memory"];
    let budget = mem["budget_bytes"].as_u64().expect("budget_bytes");
    let used = mem["used_bytes"].as_u64().expect("used_bytes");
    let residents = mem["resident_models"].as_array().expect("resident_models");
    assert!(budget > 0);
    assert!(used > 0 && used <= budget);
    assert_eq!(residents.len(), 2);
    let resident_ids: Vec<&str> = residents
        .iter()
        .filter_map(|r| r["model_id"].as_str())
        .collect();
    assert!(resident_ids.contains(&format!("local_mlx:{path_a}").as_str()));
    assert!(resident_ids.contains(&format!("local_mlx:{path_b}").as_str()));

    let snapshot = runtime.discover_local_models(true, None).await;
    let loaded_flags: Vec<&str> = snapshot
        .local_models
        .iter()
        .filter(|m| m.is_loaded)
        .map(|m| m.display_name.as_str())
        .collect();
    assert!(loaded_flags.contains(&"small-a"));
    assert!(loaded_flags.contains(&"small-b"));

    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(runtime.registry().touch_current(&path_a));

    let half_plus = budget / 2 + 1024;
    runtime.set_resident_memory_bytes(&path_a, "local_mlx", half_plus);
    runtime.set_resident_memory_bytes(&path_b, "local_mlx", half_plus);

    let res_c = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: format!("local_mlx:{path_c}"),
                engine: Some("local_mlx".into()),
                local_path: Some(path_c.clone()),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("load C should evict LRU model B");
    let evicted: Vec<&str> = res_c["evicted"]
        .as_array()
        .expect("evicted")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(evicted, vec![format!("local_mlx:{path_b}")]);
    assert_eq!(unloads.load(Ordering::SeqCst), 1);
    let loaded_after_c: Vec<&str> = res_c["loaded"]
        .as_array()
        .expect("loaded")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(loaded_after_c.contains(&path_a.as_str()));
    assert!(loaded_after_c.contains(&path_c.as_str()));
    assert!(!loaded_after_c.contains(&path_b.as_str()));

    let unload_a = runtime.unload(&path_a).await;
    assert_eq!(unload_a["is_loaded"], false);
    assert_eq!(unload_a["loaded"], json!([path_c]));
    assert_eq!(
        unload_a["memory"]["resident_models"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    server.abort();
}
