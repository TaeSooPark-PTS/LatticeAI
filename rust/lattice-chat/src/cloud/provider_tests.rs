use super::*;

fn write_json(dir: &Path, name: &str, value: Value) {
    std::fs::write(dir.join(name), value.to_string()).unwrap();
}

fn empty_input() -> ResolveInput {
    ResolveInput {
        api_key: None,
        base_url: None,
        model: None,
        path_dirs: vec![PathBuf::from("/no/such/bin/dir")],
    }
}

#[test]
fn file_api_key_wins_over_env_and_cli() {
    let dir = tempfile::tempdir().unwrap();
    write_json(
        dir.path(),
        CLOUD_PROVIDER_FILE,
        json!({
            "mode": "api_key",
            "provider": "openai_compatible",
            "model": "file-model",
            "base_url": "http://127.0.0.1:9/v1",
            "api_key": "from-file",
        }),
    );
    let input = ResolveInput {
        api_key: Some("from-env".into()),
        path_dirs: vec![PathBuf::from("/no/such")],
        ..ResolveInput::default()
    };
    let provider = CloudProvider::resolve_with(dir.path(), &input).unwrap();
    assert_eq!(provider.mode(), CloudMode::ApiKey);
    assert_eq!(provider.model(), "file-model");
    assert_eq!(provider.name(), "openai_compatible");
    assert!(provider.configured());
}

#[test]
fn a_migrated_key_ref_that_cannot_be_read_falls_back_to_the_env_key() {
    let dir = tempfile::tempdir().unwrap();
    write_json(
        dir.path(),
        CLOUD_PROVIDER_FILE,
        json!({
            "mode": "api_key",
            "provider": "openai_compatible",
            "model": "file-model",
            "base_url": "http://127.0.0.1:9/v1",
            "api_key_ref": {"service": "ai.lattice.ltcai.test", "account": "absent-account-for-tests"},
        }),
    );
    let without_env = CloudProvider::resolve_with(dir.path(), &empty_input()).unwrap();
    assert!(!without_env.configured());
    let input = ResolveInput {
        api_key: Some("from-env".into()),
        path_dirs: vec![PathBuf::from("/no/such")],
        ..ResolveInput::default()
    };
    let provider = CloudProvider::resolve_with(dir.path(), &input).unwrap();
    assert_eq!(provider.model(), "file-model");
    assert!(provider.configured());
}

#[test]
fn env_key_wins_over_cli_when_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let input = ResolveInput {
        api_key: Some("env-key".into()),
        model: Some("env-model".into()),
        path_dirs: vec![PathBuf::from("/no/such")],
        ..ResolveInput::default()
    };
    let provider = CloudProvider::resolve_with(dir.path(), &input).unwrap();
    assert_eq!(provider.mode(), CloudMode::ApiKey);
    assert_eq!(provider.model(), "env-model");
    assert_eq!(provider.name(), "openai_compatible");
}

#[test]
fn agy_on_path_is_gemini_cli_oauth() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let agy = bin_dir.join("agy");
    std::fs::write(&agy, "#!/bin/sh\necho agy\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let provider = CloudProvider::resolve_with(
        dir.path(),
        &ResolveInput {
            path_dirs: vec![bin_dir],
            ..ResolveInput::default()
        },
    )
    .unwrap();
    assert_eq!(provider.mode(), CloudMode::CliOauth);
    assert_eq!(provider.name(), "gemini");
    assert_eq!(provider.model(), AGY_DEFAULT_MODEL);
}

#[test]
fn grok_is_chosen_when_agy_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let grok = bin_dir.join("grok");
    std::fs::write(&grok, "#!/bin/sh\necho grok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let provider = CloudProvider::resolve_with(
        dir.path(),
        &ResolveInput {
            path_dirs: vec![bin_dir],
            ..ResolveInput::default()
        },
    )
    .unwrap();
    assert_eq!(provider.name(), "xai");
    assert_eq!(provider.model(), GROK_DEFAULT_MODEL);
    assert_eq!(provider.mode(), CloudMode::CliOauth);
}

#[test]
fn nothing_configured_is_none() {
    let dir = tempfile::tempdir().unwrap();
    assert!(CloudProvider::resolve_with(dir.path(), &empty_input()).is_none());
}

#[test]
fn compose_prompt_joins_system_context_and_question() {
    let text = compose_prompt(
        crate::cloud::HYBRID_SYSTEM_PROMPT,
        "수도는?",
        "- [Note] 서울",
    );
    assert!(text.starts_with("You are assisting"));
    assert!(text.contains("Local Knowledge Graph context"));
    assert!(text.contains("서울"));
    assert!(text.ends_with("수도는?"));
    let bare = compose_prompt("sys", "q", "");
    assert_eq!(bare, "sys\n\nq");
}

/// PowerShell can need many seconds for its first start on a busy Windows computer.
const PATIENCE: Duration = Duration::from_secs(60);

#[cfg(unix)]
fn fixture_cli(
    dir: &std::path::Path,
    unix: &str,
    _windows: &str,
) -> (std::path::PathBuf, Vec<String>) {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join("provider-cli");
    std::fs::write(&script, format!("#!/bin/sh\n{unix}\n")).expect("write CLI");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("set executable mode");
    (script, vec!["-p".into(), "{prompt}".into()])
}

#[cfg(windows)]
fn fixture_cli(
    _dir: &std::path::Path,
    _unix: &str,
    windows: &str,
) -> (std::path::PathBuf, Vec<String>) {
    let root = std::env::var_os("SystemRoot").expect("Windows system root");
    let shell = std::path::PathBuf::from(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        windows,
    ]
    .map(str::to_string)
    .into();
    (shell, args)
}

#[tokio::test]
async fn a_fake_cli_yields_its_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let (program, args) = fixture_cli(
        dir.path(),
        "echo canned-from-cli",
        "[Console]::Out.WriteLine('canned-from-cli')",
    );
    let dispatch = lattice_egress::DispatchStatus::default();
    let provider = CloudProvider::cli_oauth(&program, args, "gemini", AGY_DEFAULT_MODEL, PATIENCE)
        .with_dispatch_status(dispatch.clone());
    assert!(!dispatch.started());
    let mut pieces = Vec::new();
    provider
        .stream("sys", "q", "", &mut |piece| {
            pieces.push(piece.to_string());
            true
        })
        .await
        .unwrap();
    assert!(dispatch.started());
    assert_eq!(pieces, ["canned-from-cli"]);
}

#[tokio::test]
async fn a_hanging_cli_is_killed_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (program, args) = fixture_cli(dir.path(), "exec sleep 30", "Start-Sleep -Seconds 30");
    let provider = CloudProvider::cli_oauth(
        &program,
        args,
        "gemini",
        AGY_DEFAULT_MODEL,
        Duration::from_millis(200),
    );
    let error = provider
        .stream("s", "u", "", &mut |_| true)
        .await
        .unwrap_err();
    assert!(error.contains("timed out"), "{error}");
}

#[tokio::test]
async fn a_nonzero_cli_exit_is_an_honest_error() {
    let dir = tempfile::tempdir().unwrap();
    let (program, args) = fixture_cli(
        dir.path(),
        "echo boom >&2; exit 3",
        "[Console]::Error.WriteLine('boom'); exit 3",
    );
    let provider = CloudProvider::cli_oauth(&program, args, "xai", GROK_DEFAULT_MODEL, PATIENCE);
    let error = provider
        .stream("s", "u", "", &mut |_| true)
        .await
        .unwrap_err();
    assert!(error.contains("exited 3"), "{error}");
    assert!(error.contains("boom"), "{error}");
}

fn gateway() -> crate::inference::ChatInference {
    crate::inference::ChatInference::new(std::sync::Arc::new(
        lattice_harness::gateway_factory::GatewayFactory::new(),
    ))
}

#[tokio::test]
async fn a_gated_cli_answers_through_the_gateway_with_the_same_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let (program, args) = fixture_cli(
        dir.path(),
        "echo canned-from-cli",
        "[Console]::Out.WriteLine('canned-from-cli')",
    );
    let provider = CloudProvider::cli_oauth(&program, args, "gemini", AGY_DEFAULT_MODEL, PATIENCE);
    let inference = gateway();
    let caller = crate::inference::ChatCaller::new(Some("a@example.com"), Some("ws"));
    let mut direct = Vec::new();
    provider
        .stream("sys", "q", "ctx", &mut |piece| {
            direct.push(piece.to_string());
            true
        })
        .await
        .unwrap();
    let mut gated = Vec::new();
    provider
        .stream_gated(
            Some(ChatGate {
                inference: &inference,
                caller: &caller,
            }),
            "sys",
            "q",
            "ctx",
            &mut |piece| {
                gated.push(piece.to_string());
                true
            },
        )
        .await
        .unwrap();
    assert_eq!(direct, gated);
    let events = inference.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].engine, "gemini");
    assert_eq!(
        events[0].task,
        lattice_harness_api::model::TaskClass::GroundedAnswer
    );
}

#[tokio::test]
async fn a_gated_cli_failure_keeps_the_honest_error() {
    let dir = tempfile::tempdir().unwrap();
    let (program, args) = fixture_cli(
        dir.path(),
        "echo boom >&2; exit 3",
        "[Console]::Error.WriteLine('boom'); exit 3",
    );
    let provider = CloudProvider::cli_oauth(&program, args, "xai", GROK_DEFAULT_MODEL, PATIENCE);
    let inference = gateway();
    let caller = crate::inference::ChatCaller::local();
    let direct = provider
        .stream("s", "u", "", &mut |_| true)
        .await
        .unwrap_err();
    let gated = provider
        .stream_gated(
            Some(ChatGate {
                inference: &inference,
                caller: &caller,
            }),
            "s",
            "u",
            "",
            &mut |_| true,
        )
        .await
        .unwrap_err();
    assert_eq!(direct, gated);
    assert!(inference.events().is_empty());
}

#[test]
fn status_none_matches_the_ui_contract() {
    let value = CloudStatus::none().to_value();
    assert_eq!(value["configured"], false);
    assert_eq!(value["mode"], "none");
    assert!(value["provider"].is_null());
    assert!(value["model"].is_null());
    assert!(value["detail"].is_null());
}
