use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use lattice_egress::Client;
use tokio::sync::{oneshot, watch};

use super::command::{resolve_worker_command, HostProbe, WorkerCommand};
use super::health::{check_health, wait_for_health};
use super::port::{find_free_port, is_port_free, DEFAULT_SCAN_ATTEMPTS};
use super::process::{spawn_worker, WorkerDirs};
use super::status::{origin_for, WorkerStatus};
use super::{SupervisorConfig, SupervisorError};

/// How soon a worker that missed a probe is asked again.
const REPROBE: Duration = Duration::from_secs(5);

async fn wait_while_stopping(
    child: &mut tokio::process::Child,
    grace: Duration,
) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(windows)]
    {
        if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
            return status;
        }
        child.start_kill()?;
    }
    #[cfg(not(windows))]
    let _ = grace;
    child.wait().await
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub running: bool,
    pub healthy: bool,
    pub pid: Option<u32>,
    pub command: Option<WorkerCommand>,
    pub restarts: u32,
    pub last_error: Option<String>,
    pub started_at: Option<Instant>,
    pub started: bool,
}

pub(crate) struct Shared {
    pub config: SupervisorConfig,
    pub probe: Arc<dyn HostProbe>,
    pub client: Client,
    process_port: AtomicU16,
    pub deferred: bool,
    state: Mutex<State>,
}

impl Shared {
    #[cfg(test)]
    pub fn new(config: SupervisorConfig, probe: Arc<dyn HostProbe>, client: Client) -> Self {
        let process_port = config.port;
        Self::with_mode(config, probe, client, process_port, false)
    }

    pub fn with_mode(
        config: SupervisorConfig,
        probe: Arc<dyn HostProbe>,
        client: Client,
        process_port: u16,
        deferred: bool,
    ) -> Self {
        Self {
            config,
            probe,
            client,
            process_port: AtomicU16::new(process_port),
            deferred,
            state: Mutex::new(State::default()),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub fn process_port(&self) -> u16 {
        self.process_port.load(Ordering::SeqCst)
    }

    pub fn origin(&self) -> String {
        origin_for(self.process_port())
    }

    pub fn claim_process_port(&self) -> u16 {
        let current = self.process_port();
        if !self.deferred || is_port_free(current) {
            return current;
        }
        let reserved = [self.config.port, self.config.gateway_port.unwrap_or(0)];
        let start = current.checked_add(1).unwrap_or(self.config.port);
        match find_free_port(start, DEFAULT_SCAN_ATTEMPTS, &reserved) {
            Ok(port) => {
                self.process_port.store(port, Ordering::SeqCst);
                port
            }
            Err(_) => current,
        }
    }

    pub fn snapshot(&self) -> WorkerStatus {
        let state = self.state();
        WorkerStatus {
            running: state.running,
            healthy: state.healthy,
            ready: state.started
                && (state.healthy
                    || self.deferred
                    || self.config.worker_mode == super::WorkerMode::Disabled),
            pid: state.pid,
            port: self.config.port,
            origin: origin_for(self.config.port),
            command: state.command.as_ref().map(WorkerCommand::display),
            command_origin: state.command.as_ref().map(|cmd| cmd.origin),
            cwd: state
                .command
                .as_ref()
                .and_then(|cmd| cmd.cwd.as_ref())
                .map(|cwd| cwd.to_string_lossy().into_owned()),
            restarts: state.restarts,
            last_error: state.last_error.clone(),
            supervised: self.config.supervise
                && self.config.worker_mode != super::WorkerMode::Disabled,
            uptime_seconds: state
                .running
                .then(|| state.started_at.map(|at| at.elapsed().as_secs()))
                .flatten(),
        }
    }

    pub fn record_error(&self, message: String) {
        self.state().last_error = Some(message);
    }

    pub fn observe_health(&self, healthy: bool) {
        let mut state = self.state();
        state.healthy = healthy && (state.running || !self.config.supervise);
    }
}

/// The rest between two probes: the shared clock while the worker is well, and short probes of
/// its own after one that failed.
async fn rest_between_probes(config: &SupervisorConfig, failures: u32) {
    if failures == 0 {
        lattice_base::resource::grid_wait(config.health_poll_interval).await;
    } else {
        tokio::time::sleep(config.health_poll_interval.min(REPROBE)).await;
    }
}

pub(crate) async fn sleep_or_stop(stop_rx: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    let signalled = tokio::select! {
        _ = tokio::time::sleep(delay) => false,
        result = stop_rx.changed() => result.is_ok(),
    };
    signalled || *stop_rx.borrow()
}

pub(crate) async fn run_health_poller(shared: Arc<Shared>, mut stop_rx: watch::Receiver<bool>) {
    let mut failures = u32::from(!shared.state().healthy);
    loop {
        tokio::select! {
            () = rest_between_probes(&shared.config, failures) => {}
            _ = stop_rx.changed() => {}
        }
        if *stop_rx.borrow() {
            return;
        }
        let healthy = check_health(&shared.client, &shared.origin()).await;
        failures = if healthy {
            0
        } else {
            failures.saturating_add(1)
        };
        shared.observe_health(healthy);
    }
}

type Gate = Option<oneshot::Sender<Result<(), SupervisorError>>>;

fn open_gate(gate: &mut Gate, result: Result<(), SupervisorError>) {
    if let Some(sender) = gate.take() {
        let _ = sender.send(result);
    }
}

pub(crate) async fn run_monitor(
    shared: Arc<Shared>,
    mut stop_rx: watch::Receiver<bool>,
    gate: oneshot::Sender<Result<(), SupervisorError>>,
) {
    let mut gate: Gate = Some(gate);
    let mut attempt: u32 = 0;

    loop {
        if *stop_rx.borrow() {
            break;
        }
        let process_port = shared.claim_process_port();
        let origin = origin_for(process_port);
        let command = match resolve_worker_command(shared.probe.as_ref(), process_port) {
            Ok(command) => command,
            Err(err) => {
                let error = SupervisorError::Resolve(err);
                shared.record_error(error.to_string());
                open_gate(&mut gate, Err(error));
                break;
            }
        };
        {
            let mut state = shared.state();
            state.command = Some(command.clone());
        }

        let child = spawn_worker(
            &command,
            process_port,
            shared.config.gateway_port,
            WorkerDirs {
                runtime: shared.config.runtime_dir.as_deref(),
                logs: shared.config.log_dir.as_deref(),
            },
            shared.probe.as_ref(),
            &shared.config.extra_env,
            shared.config.worker_token.as_ref(),
        );
        let mut child = match child {
            Ok(child) => child,
            Err(err) => {
                let error = SupervisorError::Spawn(format!(
                    "failed to start worker '{}': {err}",
                    command.display()
                ));
                shared.record_error(error.to_string());
                open_gate(&mut gate, Err(error));
                attempt += 1;
                if !shared.config.backoff.may_retry(attempt) {
                    break;
                }
                shared.state().restarts += 1;
                if sleep_or_stop(&mut stop_rx, shared.config.backoff.delay_for(attempt)).await {
                    break;
                }
                continue;
            }
        };

        let pid = child.id();
        {
            let mut state = shared.state();
            state.running = true;
            state.healthy = false;
            state.pid = pid;
            state.started_at = Some(Instant::now());
        }
        let run_started = Instant::now();

        let gate_result = tokio::select! {
            result = wait_for_health(
                &shared.client,
                &origin,
                shared.config.health_interval,
                shared.config.health_deadline,
            ) => Some(result),
            changed = stop_rx.changed() => {
                let _ = changed;
                None
            }
        };
        match gate_result {
            Some(Ok(_)) => {
                shared.state().healthy = true;
                open_gate(&mut gate, Ok(()));
            }
            Some(Err(timeout)) => {
                let error = SupervisorError::Health(timeout.to_string());
                shared.record_error(error.to_string());
                open_gate(&mut gate, Err(error));
                let _ = child.kill().await;
            }
            None => {
                open_gate(
                    &mut gate,
                    Err(SupervisorError::Stopped(
                        "supervisor stopped while waiting for the worker health gate".into(),
                    )),
                );
            }
        }

        const MAX_CONSECUTIVE_HEALTH_FAILURES: u32 = 3;
        let mut consecutive_failures: u32 = 0;
        let exit = loop {
            if *stop_rx.borrow() {
                break wait_while_stopping(&mut child, shared.config.stop_grace).await;
            }
            tokio::select! {
                res = child.wait() => break res,
                _ = stop_rx.changed() => {
                    break wait_while_stopping(&mut child, shared.config.stop_grace).await;
                }
                () = rest_between_probes(&shared.config, consecutive_failures) => {
                    if *stop_rx.borrow() {
                        break wait_while_stopping(&mut child, shared.config.stop_grace).await;
                    }
                    let ok = check_health(&shared.client, &origin).await;
                    shared.observe_health(ok);
                    if ok {
                        consecutive_failures = 0;
                    } else {
                        consecutive_failures += 1;
                        if consecutive_failures >= MAX_CONSECUTIVE_HEALTH_FAILURES && !*stop_rx.borrow() {
                            shared.record_error(format!(
                                "watchdog restarting unresponsive worker after {consecutive_failures} failed health probes"
                            ));
                            let _ = child.kill().await;
                            break child.wait().await;
                        }
                    }
                }
            }
        };
        let stopping = *stop_rx.borrow();
        {
            let mut state = shared.state();
            state.running = false;
            state.healthy = false;
            state.pid = None;
            state.started_at = None;
            match &exit {
                Ok(_) if stopping => {}
                Ok(status) => {
                    state.last_error = Some(format!("worker exited with {status}"));
                }
                Err(err) => {
                    state.last_error = Some(format!("unable to reap worker: {err}"));
                }
            }
        }

        if stopping {
            break;
        }
        if shared.config.backoff.resets(run_started.elapsed()) {
            attempt = 0;
        }
        attempt += 1;
        if !shared.config.backoff.may_retry(attempt) {
            shared.record_error(format!(
                "worker crashed {attempt} times; giving up after {} restart attempts",
                shared.config.backoff.max_attempts
            ));
            break;
        }
        shared.state().restarts += 1;
        if sleep_or_stop(&mut stop_rx, shared.config.backoff.delay_for(attempt)).await {
            break;
        }
    }

    let mut state = shared.state();
    state.running = false;
    state.healthy = false;
    state.pid = None;
    state.started_at = None;
}

#[cfg(test)]
mod tests {
    use super::super::command::{CommandOrigin, StaticProbe};
    use super::super::health::http_client;
    use super::*;

    fn shared(supervise: bool) -> Arc<Shared> {
        let mut config = SupervisorConfig::new(4825);
        config.supervise = supervise;
        Arc::new(Shared::new(
            config,
            Arc::new(StaticProbe::new()),
            http_client().expect("client"),
        ))
    }

    #[test]
    fn snapshot_reports_the_resolved_command_and_origin() {
        let shared = shared(true);
        {
            let mut state = shared.state();
            state.command = Some(WorkerCommand {
                program: "/usr/bin/python3".into(),
                args: vec!["-m".into(), "latticeai.cli.entrypoint".into()],
                cwd: Some("/work".into()),
                python_root: None,
                origin: CommandOrigin::PythonModule,
            });
            state.restarts = 3;
        }
        let snapshot = shared.snapshot();
        assert_eq!(
            snapshot.command.as_deref(),
            Some("/usr/bin/python3 -m latticeai.cli.entrypoint")
        );
        assert_eq!(snapshot.command_origin, Some(CommandOrigin::PythonModule));
        assert_eq!(snapshot.cwd.as_deref(), Some("/work"));
        assert_eq!(snapshot.restarts, 3);
        assert_eq!(snapshot.uptime_seconds, None);
    }

    #[test]
    fn a_stopped_worker_is_never_reported_healthy() {
        let shared = shared(true);
        shared.observe_health(true);
        assert!(!shared.state().healthy, "not running ⇒ not healthy");
        shared.state().running = true;
        shared.observe_health(true);
        assert!(shared.state().healthy);
    }

    #[test]
    fn a_deferred_worker_reclaims_its_port_when_the_reserved_one_was_taken() {
        let busy = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let taken = busy.local_addr().expect("addr").port();
        let config = SupervisorConfig::new(taken.saturating_sub(1).max(1));
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client");
        let deferred = Shared::with_mode(
            config.clone(),
            Arc::new(StaticProbe::new()),
            client.clone(),
            taken,
            true,
        );
        let claimed = deferred.claim_process_port();
        assert_ne!(claimed, taken);
        assert_eq!(deferred.process_port(), claimed);
        assert_eq!(deferred.origin(), origin_for(claimed));
        let eager = Shared::with_mode(config, Arc::new(StaticProbe::new()), client, taken, false);
        assert_eq!(eager.claim_process_port(), taken);
        drop(busy);
    }

    #[test]
    fn unsupervised_mode_trusts_the_live_probe() {
        let shared = shared(false);
        shared.observe_health(true);
        assert!(shared.state().healthy);
    }

    #[test]
    fn uptime_is_reported_only_while_running() {
        let shared = shared(true);
        {
            let mut state = shared.state();
            state.running = true;
            state.started_at = Some(Instant::now());
        }
        assert_eq!(shared.snapshot().uptime_seconds, Some(0));
    }

    #[tokio::test]
    async fn sleep_or_stop_returns_early_when_stopped() {
        let (tx, mut rx) = watch::channel(false);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = tx.send(true);
        });
        let started = Instant::now();
        assert!(sleep_or_stop(&mut rx, Duration::from_secs(30)).await);
        assert!(started.elapsed() < Duration::from_secs(5));
        handle.await.expect("signal task");
    }

    #[tokio::test]
    async fn sleep_or_stop_returns_false_after_a_quiet_sleep() {
        let (_tx, mut rx) = watch::channel(false);
        assert!(!sleep_or_stop(&mut rx, Duration::from_millis(5)).await);
    }
}
