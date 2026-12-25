use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::ExitCode;
use std::sync::Arc;

use lattice_host::gateway::vault::gate;
use lattice_host::gateway::{
    bind_gateway, ensure_bind_allowed, mounts, serve_gateway_with_auth_guard, GatewayState,
};
use lattice_host::supervisor::{
    find_free_port, preferred_port, EnvOverlayProbe, HostProbe, Supervisor, SupervisorConfig,
    SystemProbe, WorkerMode, DEFAULT_PORT, DEFAULT_SCAN_ATTEMPTS,
};

const USAGE: &str = "\
lattice-host — Lattice AI supervisor + loopback gateway

USAGE:
    lattice-host [serve] [OPTIONS]
    lattice-host <doctor|search|chat|ingest|models|index|backup|mcp-stdio|stop|stream> --help

OPTIONS:
    --bind <ADDR>          Bind IP address (default: LATTICEAI_BIND, then 127.0.0.1;
                           non-loopback addresses require LATTICEAI_REQUIRE_AUTH=true)
    --port <PORT>          Gateway port (default: LATTICEAI_HOST_PORT,
                           LATTICEAI_PORT, then 4825; scans upward if busy)
    --worker-port <PORT>   Pin the worker port instead of scanning
    --worker-cmd <CMD>     Explicit worker launch command override
    --worker-mode <MODE>   auto|required|disabled
    --no-spawn             Do not start a worker; front an existing one
    --no-jobs              Mount /host/jobs but never run the timer
                           (same as LATTICEAI_JOBS=0)
    -h, --help             Print this help
    -V, --version          Print the version
";

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    bind: Option<IpAddr>,
    port: Option<u16>,
    worker_port: Option<u16>,
    worker_cmd: Option<String>,
    worker_mode: Option<WorkerMode>,
    no_spawn: bool,
    no_jobs: bool,
    help: bool,
    version: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum ParseError {
    MissingValue(String),
    BadValue(String, String),
    BadBind(String, String),
    BadWorkerMode(String),
    Unknown(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::MissingValue(flag) => write!(f, "{flag} needs a value"),
            ParseError::BadValue(flag, value) => write!(f, "{flag}: '{value}' is not a port"),
            ParseError::BadBind(flag, value) => write!(f, "{flag}: '{value}' is not an IP address"),
            ParseError::BadWorkerMode(mode) => write!(
                f,
                "invalid worker mode '{mode}'. Expected auto, required or disabled"
            ),
            ParseError::Unknown(flag) => write!(f, "unknown option '{flag}'"),
        }
    }
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Options, ParseError> {
    let mut options = Options::default();
    let mut iter = args.into_iter();
    while let Some(raw_arg) = iter.next() {
        let (arg, inline) = raw_arg.split_once('=').unwrap_or((&raw_arg, ""));
        let arg = arg.to_string();
        let mut value = || {
            if raw_arg.contains('=') {
                Some(inline.to_string())
            } else {
                iter.next()
            }
        };
        match arg.as_str() {
            "--no-spawn" => options.no_spawn = true,
            "--no-jobs" => options.no_jobs = true,
            "-h" | "--help" => options.help = true,
            "-V" | "--version" => options.version = true,
            "--worker-mode" => {
                let raw = value().ok_or_else(|| ParseError::MissingValue(arg.clone()))?;
                options.worker_mode = Some(match raw.as_str() {
                    "auto" => WorkerMode::Auto,
                    "required" => WorkerMode::Required,
                    "disabled" => WorkerMode::Disabled,
                    _ => return Err(ParseError::BadWorkerMode(raw)),
                });
            }
            "--host" | "--bind" => {
                let raw = value().ok_or_else(|| ParseError::MissingValue(arg.clone()))?;
                let ip = if arg == "--host" && raw.eq_ignore_ascii_case("localhost") {
                    Ipv4Addr::LOCALHOST.into()
                } else {
                    raw.parse::<IpAddr>()
                        .map_err(|_| ParseError::BadBind(arg.clone(), raw.clone()))?
                };
                options.bind = Some(ip);
            }
            "--worker-cmd" => {
                let raw = value().ok_or_else(|| ParseError::MissingValue(arg.clone()))?;
                if raw.trim().is_empty() {
                    return Err(ParseError::MissingValue(arg));
                }
                options.worker_cmd = Some(raw);
            }
            "--port" | "--worker-port" => {
                let raw = value().ok_or_else(|| ParseError::MissingValue(arg.clone()))?;
                let port = raw
                    .parse::<u16>()
                    .map_err(|_| ParseError::BadValue(arg.clone(), raw.clone()))?;
                if arg == "--port" {
                    options.port = Some(port);
                } else {
                    options.worker_port = Some(port);
                }
            }
            other => return Err(ParseError::Unknown(other.to_string())),
        }
    }
    Ok(options)
}

fn parse_require_auth(probe: &dyn HostProbe) -> bool {
    probe
        .env_var("LATTICEAI_REQUIRE_AUTH")
        .map(|raw| {
            matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn resolve_bind_ip(options: &Options, probe: &dyn HostProbe) -> Result<IpAddr, String> {
    if let Some(ip) = options.bind {
        return Ok(ip);
    }
    if let Some(raw) = probe
        .env_var("LATTICEAI_BIND")
        .filter(|v| !v.trim().is_empty())
    {
        return raw
            .trim()
            .parse::<IpAddr>()
            .map_err(|_| format!("LATTICEAI_BIND: '{}' is not a valid IP address", raw.trim()));
    }
    Ok(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

fn log(message: &str) {
    tracing::info!("{message}");
}

fn choose_gateway_port(options: &Options, probe: &dyn HostProbe) -> Result<u16, String> {
    let preferred = options
        .port
        .unwrap_or_else(|| preferred_port(probe, &["LATTICEAI_HOST_PORT", "LATTICEAI_PORT"]));
    find_free_port(preferred, DEFAULT_SCAN_ATTEMPTS, &[]).map_err(|err| err.to_string())
}

fn choose_worker_port(
    options: &Options,
    probe: &dyn HostProbe,
    gateway_port: u16,
) -> Result<u16, String> {
    if let Some(port) = options.worker_port {
        return Ok(port);
    }
    if options.no_spawn {
        return Ok(preferred_port(probe, &["LATTICEAI_PORT"]));
    }
    let start = gateway_port.checked_add(1).unwrap_or(DEFAULT_PORT);
    find_free_port(start, DEFAULT_SCAN_ATTEMPTS, &[gateway_port]).map_err(|err| err.to_string())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(windows)]
    let terminate = async {
        match tokio::signal::windows::ctrl_break() {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(any(unix, windows)))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    log("shutdown signal received");
}

fn jobs_should_run(options: &Options, env_value: Option<&str>) -> bool {
    !options.no_jobs && !options.no_spawn && mounts::jobs_enabled(env_value)
}

fn ensure_supported_storage_engine(probe: &dyn HostProbe) -> Result<(), String> {
    if let Some(raw) = probe
        .env_var("LATTICEAI_STORAGE_ENGINE")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
    {
        if matches!(raw.as_str(), "postgres" | "postgresql") {
            return Err(
                "LATTICEAI_STORAGE_ENGINE=postgres is not supported as a live primary store \
                 in lattice-host: SQLite is the authoritative local Brain store, and \
                 PostgreSQL/pgvector is an export/migration target via /api/brain/storage/migrate-postgres."
                    .into(),
            );
        }
    }
    Ok(())
}

async fn run(options: Options) -> Result<(), String> {
    let mut env_overrides: Vec<(String, String)> = Vec::new();
    if let Some(cmd) = options.worker_cmd.as_ref() {
        env_overrides.push(("LATTICEAI_DESKTOP_BACKEND_CMD".to_string(), cmd.clone()));
    }
    if options.worker_mode == Some(WorkerMode::Auto) {
        env_overrides.push(("LATTICEAI_WORKER_MODE".into(), "auto".into()));
    }
    let probe: Arc<dyn HostProbe> = if env_overrides.is_empty() {
        Arc::new(SystemProbe)
    } else {
        Arc::new(EnvOverlayProbe::new(Arc::new(SystemProbe), env_overrides))
    };
    let home = lattice_host::supervisor::worker_env::ltcai_home(&*probe);
    let log_path =
        lattice_host::logging::init(lattice_host::logging::log_dir(home.as_deref()).as_deref());
    ensure_supported_storage_engine(&*probe)?;
    let bind_ip = resolve_bind_ip(&options, &*probe)?;
    let require_auth = parse_require_auth(&*probe);
    let gateway_port = choose_gateway_port(&options, &*probe)?;
    let addr = SocketAddr::new(bind_ip, gateway_port);
    ensure_bind_allowed(&addr, require_auth).map_err(|err| err.to_string())?;
    let worker_port = choose_worker_port(&options, &*probe, gateway_port)?;

    let required = options.worker_mode.map_or_else(
        || {
            probe
                .env_var("LATTICEAI_WORKER_MODE")
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("required"))
        },
        |mode| mode == WorkerMode::Required,
    );
    let mut config = SupervisorConfig::new(worker_port).with_system_dirs(&*probe);
    config.supervise = !options.no_spawn;
    if let Some(mode) = options.worker_mode {
        config = config.with_worker_mode(mode);
    }
    config.gateway_port = Some(gateway_port);
    let agent_root = config.agent_root();
    match lattice_host::egress::start()? {
        lattice_host::egress::Route::Daemon(path) => {
            log(&format!(
                "outside connections go through {}",
                path.display()
            ));
        }
        lattice_host::egress::Route::Direct => {
            tracing::warn!(
                "no lattice-egressd belongs to this build; this process connects itself"
            );
        }
    }
    let supervisor = Supervisor::with_probe(config, Arc::clone(&probe))
        .map_err(|err| format!("cannot create the supervisor: {err}"))?;

    let listener = bind_gateway(addr, require_auth)
        .await
        .map_err(|err| err.to_string())?;
    let bound = listener
        .local_addr()
        .map(|addr| addr.to_string())
        .unwrap_or_else(|_| addr.to_string());

    log(&format!("version {}", lattice_host::VERSION));
    if let Some(path) = &log_path {
        log(&format!("logging to {}", path.display()));
    }
    log(&format!("gateway listening on http://{bound}"));
    if !bind_ip.is_loopback() {
        log("non-loopback bind enabled with LATTICEAI_REQUIRE_AUTH=true");
    }
    log(&format!("worker origin {}", supervisor.worker_origin()));
    if options.no_spawn {
        log("--no-spawn: fronting an existing worker, nothing will be started");
    }

    let (listener, passed) = gate::pass_from_env(
        listener,
        bind_ip,
        || {
            log(&format!(
                "the data folder is not open yet; see http://{bound}"
            ))
        },
        shutdown_signal(),
    )
    .await
    .map_err(|err| err.to_string())?;
    if passed == gate::Passed::Stopped {
        return Ok(());
    }

    let mut state = GatewayState::with_client(Arc::new(supervisor.clone()), supervisor.client())
        .map_err(|err| format!("cannot build gateway state: {err}"))?
        .with_supervisor(supervisor.clone())
        .with_bind(bind_ip);
    if let Some(root) = agent_root {
        state = state.with_agent_root(root);
    }
    let state = state
        .open_product()
        .map_err(|err| format!("cannot assemble the product surface: {err}"))?;
    log(&format!(
        "serving {} product routes natively; {} paths proxy to the worker",
        lattice_host::gateway::product::mounted_route_count(),
        lattice_host::worker_gateway::allowlist::Allowlist::shared().len(),
    ));

    let product = state
        .product()
        .ok_or_else(|| "product surface missing after open_product".to_string())?;
    let triggers = product.workflow_designer.triggers();
    let ledger = state.harness().map(|runtime| runtime.ledger());
    let scheduler = mounts::scheduler_for_product_with_ledger(
        &supervisor.worker_origin(),
        supervisor.client(),
        product,
        ledger,
    );
    let auth = Arc::clone(&product.auth);
    let state = Arc::new(state.with_jobs(Arc::clone(&scheduler)));
    let publication = match listener.local_addr() {
        Ok(local) => match lattice_host::gateway::discovery::publish(local, Some(&auth)) {
            Ok(publication) => {
                log(&format!(
                    "discovery file {} (local token {})",
                    publication.path().display(),
                    auth.local_token_policy().as_str()
                ));
                Some(publication)
            }
            Err(error) => {
                log(&format!("discovery file not written: {error}"));
                None
            }
        },
        Err(_) => None,
    };
    if auth.local_token_policy() == lattice_auth::LocalTokenPolicy::Required {
        log("open the app with `ltcai open` (the browser needs this install's access link)");
    }

    if required {
        let started = supervisor.start().await;
        if !started.as_ref().is_ok_and(|status| status.healthy) {
            supervisor.stop().await;
            return Err(match started {
                Ok(_) => "required worker failed its health check".into(),
                Err(error) => format!("required worker did not start: {error}"),
            });
        }
    }

    let run_jobs = jobs_should_run(&options, std::env::var(mounts::JOBS_ENV).ok().as_deref());
    let (jobs_stop_tx, jobs_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (triggers_stop_tx, triggers_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let jobs_task = run_jobs.then(|| {
        log(&format!(
            "jobs scheduler every {}s against {} (autoresume {})",
            scheduler.config().interval.as_secs(),
            scheduler.config().worker_origin,
            if scheduler.config().autoresume {
                "on"
            } else {
                "off"
            },
        ));
        Arc::clone(&scheduler).spawn(async move {
            let _ = jobs_stop_rx.await;
        })
    });
    let triggers_task = run_jobs.then(|| {
        log("automation trigger scheduler started");
        Arc::clone(&triggers).spawn_loop(async move {
            let _ = triggers_stop_rx.await;
        })
    });
    if !run_jobs {
        log("jobs scheduler not started; /host/jobs is manual only");
    }

    let starter = supervisor.clone();
    let start_task = (!required).then(|| {
        lattice_base::resource::tasks::spawn(
            "host.serve_start",
            lattice_base::resource::WorkClass::Foreground,
            async move {
                match starter.start().await {
                    Ok(status) if status.healthy => {
                        if let Some(command) = &status.command {
                            log(&format!("worker command: {command}"));
                        }
                        log(&format!(
                            "worker healthy on {} (pid {:?})",
                            status.origin, status.pid
                        ));
                    }
                    Ok(_) => log("worker is idle"),
                    Err(err) => log(&format!("worker did not come up: {err}")),
                }
            },
        )
    });

    let result = serve_gateway_with_auth_guard(
        listener,
        Arc::clone(&state),
        require_auth,
        shutdown_signal(),
    )
    .await;
    if let Some(task) = start_task {
        let _ = task.await;
    }
    let _ = jobs_stop_tx.send(());
    let _ = triggers_stop_tx.send(());
    if let Some(handle) = jobs_task {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
    }
    if let Some(handle) = triggers_task {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
    }
    drop(publication);
    if let Some(product) = state.product() {
        product.native_runtime.models.unload_all().await;
    }
    let final_status = supervisor.stop().await;
    log(&format!(
        "stopped (restarts: {}, last error: {})",
        final_status.restarts,
        final_status.last_error.as_deref().unwrap_or("none")
    ));
    result.map_err(|err| err.to_string())
}

pub async fn entry(args: Vec<String>) -> ExitCode {
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(err) => {
            eprintln!("lattice-host: {err}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if options.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if options.version {
        println!("lattice-host {}", lattice_host::VERSION);
        return ExitCode::SUCCESS;
    }
    match run(options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            log(&err);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_host::supervisor::StaticProbe;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_means_all_defaults() {
        assert_eq!(parse_args(args(&[])).expect("parse"), Options::default());
    }

    #[test]
    fn ports_and_flags_parse() {
        let options = parse_args(args(&[
            "--port",
            "5000",
            "--worker-port",
            "5001",
            "--no-spawn",
            "--no-jobs",
        ]))
        .expect("parse");
        assert_eq!(options.port, Some(5000));
        assert_eq!(options.worker_port, Some(5001));
        assert!(options.no_spawn);
        assert!(options.no_jobs);
    }

    #[test]
    fn the_jobs_timer_needs_a_worker_of_our_own_and_no_veto() {
        let default = Options::default();
        assert!(jobs_should_run(&default, None));
        assert!(jobs_should_run(&default, Some("1")));
        assert!(
            !jobs_should_run(&default, Some("0")),
            "LATTICEAI_JOBS=0 switches the timer off"
        );
        assert!(
            !jobs_should_run(
                &Options {
                    no_jobs: true,
                    ..Options::default()
                },
                Some("1")
            ),
            "--no-jobs wins over the environment"
        );
        assert!(
            !jobs_should_run(
                &Options {
                    no_spawn: true,
                    ..Options::default()
                },
                None
            ),
            "a worker we did not start is not ours to drive"
        );
    }

    #[test]
    fn help_and_version_are_recognised() {
        assert!(parse_args(args(&["-h"])).expect("parse").help);
        assert!(parse_args(args(&["--help"])).expect("parse").help);
        assert!(parse_args(args(&["-V"])).expect("parse").version);
    }

    #[test]
    fn bad_input_is_rejected_with_a_readable_message() {
        assert_eq!(
            parse_args(args(&["--port"])),
            Err(ParseError::MissingValue("--port".into()))
        );
        assert_eq!(
            parse_args(args(&["--port", "70000"])),
            Err(ParseError::BadValue("--port".into(), "70000".into()))
        );
        assert_eq!(
            parse_args(args(&["--wat"])),
            Err(ParseError::Unknown("--wat".into()))
        );
        assert!(parse_args(args(&["--port", "x"]))
            .expect_err("bad")
            .to_string()
            .contains("is not a port"));
    }

    #[test]
    fn the_worker_port_sits_behind_the_gateway_port() {
        let options = Options::default();
        let probe = StaticProbe::new();
        let worker = choose_worker_port(&options, &probe, 4825).expect("worker port");
        assert!(worker > 4825, "worker must not share the gateway port");
    }

    #[test]
    fn a_pinned_worker_port_is_used_verbatim() {
        let options = Options {
            worker_port: Some(9999),
            ..Options::default()
        };
        assert_eq!(
            choose_worker_port(&options, &StaticProbe::new(), 4825).expect("port"),
            9999
        );
    }

    #[test]
    fn no_spawn_targets_the_conventional_worker_port() {
        let options = Options {
            no_spawn: true,
            ..Options::default()
        };
        let probe = StaticProbe::new();
        assert_eq!(
            choose_worker_port(&options, &probe, 4825).expect("port"),
            DEFAULT_PORT
        );
        let pinned = StaticProbe::new().with_env("LATTICEAI_PORT", "8765");
        assert_eq!(
            choose_worker_port(&options, &pinned, 4825).expect("port"),
            8765
        );
    }

    #[test]
    fn the_gateway_port_prefers_the_flag_then_the_environment() {
        let probe = StaticProbe::new().with_env("LATTICEAI_HOST_PORT", "41100");
        let flagged = Options {
            port: Some(41200),
            ..Options::default()
        };
        let chosen = choose_gateway_port(&flagged, &probe).expect("port");
        assert!(
            (41200..41200 + DEFAULT_SCAN_ATTEMPTS).contains(&chosen),
            "flag wins, scanning upward from it (got {chosen})"
        );
        let from_env = choose_gateway_port(&Options::default(), &probe).expect("port");
        assert!(
            (41100..41100 + DEFAULT_SCAN_ATTEMPTS).contains(&from_env),
            "environment is the fallback (got {from_env})"
        );
    }

    #[test]
    fn usage_documents_every_flag() {
        for flag in [
            "--bind",
            "--port",
            "--worker-port",
            "--worker-cmd",
            "--no-spawn",
            "--no-jobs",
            "--help",
            "--version",
        ] {
            assert!(USAGE.contains(flag), "{flag} missing from --help");
        }
    }

    #[test]
    fn bind_defaults_to_loopback_and_parses_explicit_addresses() {
        let probe = StaticProbe::new();
        assert_eq!(
            resolve_bind_ip(&Options::default(), &probe).unwrap(),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
        let parsed = parse_args(args(&[
            "--bind",
            "0.0.0.0",
            "--worker-cmd",
            "python3 -m latticeai.worker_app",
        ]))
        .expect("parse");
        assert_eq!(parsed.bind, Some("0.0.0.0".parse().unwrap()));
        assert_eq!(
            parsed.worker_cmd.as_deref(),
            Some("python3 -m latticeai.worker_app")
        );
        assert!(!parse_require_auth(&probe));
        assert!(parse_require_auth(
            &StaticProbe::new().with_env("LATTICEAI_REQUIRE_AUTH", "true")
        ));
    }

    #[test]
    fn postgres_storage_engine_is_refused_honestly_at_startup() {
        assert!(ensure_supported_storage_engine(&StaticProbe::new()).is_ok());
        assert!(ensure_supported_storage_engine(
            &StaticProbe::new().with_env("LATTICEAI_STORAGE_ENGINE", "sqlite")
        )
        .is_ok());
        let err = ensure_supported_storage_engine(
            &StaticProbe::new().with_env("LATTICEAI_STORAGE_ENGINE", "postgres"),
        )
        .expect_err("postgres primary engine must refuse startup");
        assert!(
            err.contains("SQLite is the authoritative local Brain store"),
            "{err}"
        );
    }
}
