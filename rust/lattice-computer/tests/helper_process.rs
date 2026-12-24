#![cfg(target_os = "linux")]
//! The two helper programs as real processes.

use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use lattice_computer::control::ledger::SharedLedger;
use lattice_computer::control::{ControlClient, HelperProgram};
use lattice_control_core::held::Gesture;
use lattice_control_core::protocol::NetworkIsolation;
use lattice_control_core::protocol::ObserveQuery;
use lattice_control_core::{AtomicKillSwitch, ControlPort};
use lattice_sys::clock;

const PATIENCE: Duration = Duration::from_secs(5);

fn within(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + limit;
    while !done() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

struct Guarded {
    worker: Child,
    guard: Child,
    ledger: SharedLedger,
}

impl Guarded {
    /// A worker that holds the left button in the middle of a drag.
    fn dragging(ages_ago_ms: u64) -> Self {
        let worker = Command::new("sleep").arg("60").spawn().expect("worker");
        let (ledger, file) = SharedLedger::create().expect("ledger");
        let started = clock::process_started(worker.id()).expect("start time");
        ledger.open_session(clock::boot_id().expect("boot"), worker.id(), started);
        let beat = clock::boot_ms().expect("clock") + PATIENCE.as_millis() as u64 - ages_ago_ms;
        let slot = ledger
            .intend(Gesture::Drag, 0, (4.0, 5.0), 1, beat, ledger.abort_epoch())
            .expect("slot");
        ledger.posted(slot).expect("posted");
        let guard = Command::new(env!("CARGO_BIN_EXE_lattice-inputguard"))
            .stdin(Stdio::from(file))
            .env_clear()
            .spawn()
            .expect("guard");
        Self {
            worker,
            guard,
            ledger,
        }
    }

    fn guard_ended(&mut self) -> Option<ExitStatus> {
        let mut status = None;
        within(PATIENCE, || {
            status = self.guard.try_wait().expect("guard state");
            status.is_some()
        });
        status
    }
}

impl Drop for Guarded {
    fn drop(&mut self) {
        for child in [&mut self.worker, &mut self.guard] {
            let _gone = child.kill();
            let _reaped = child.wait();
        }
    }
}

#[test]
fn a_killed_worker_is_noticed_and_what_it_held_is_reported() {
    let mut run = Guarded::dragging(0);
    let ledger = &run.ledger;
    assert!(within(PATIENCE, || ledger
        .guard_alive(clock::boot_ms().expect("clock"))));
    assert_eq!(ledger.abort_epoch(), 0);
    run.worker.kill().expect("SIGKILL");
    let killed = Instant::now();
    run.worker.wait().expect("reap");
    assert!(within(PATIENCE, || ledger.needs_review()));
    let took = killed.elapsed();
    assert!(took < Duration::from_millis(500), "took {took:?}");
    assert_eq!(run.ledger.abort_epoch(), 1);
    assert_eq!(run.ledger.held().len(), 1, "nothing can be let go here");
    assert!(run.guard_ended().expect("guard ends").success());
}

#[test]
fn a_worker_that_stops_answering_while_it_holds_something_is_ended() {
    let mut run = Guarded::dragging(PATIENCE.as_millis() as u64);
    let ledger = &run.ledger;
    let mut status = None;
    let worker = &mut run.worker;
    assert!(within(PATIENCE, || {
        status = worker.try_wait().expect("worker state");
        status.is_some()
    }));
    assert!(!status.expect("ended").success());
    assert!(within(PATIENCE, || ledger.needs_review()));
    assert!(run.guard_ended().expect("guard ends").success());
}

/// Whether this machine lets an ordinary program have a network of its own.
fn namespaces_allowed() -> bool {
    Command::new("unshare")
        .args(["--user", "--net", "true"])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn helper() -> std::sync::Arc<ControlClient> {
    let path = PathBuf::from(env!("CARGO_BIN_EXE_lattice-control"));
    ControlClient::new(HelperProgram { path }, AtomicKillSwitch::new())
}

#[tokio::test]
async fn the_control_program_answers_only_when_it_has_no_network() {
    let client = helper();
    let greeting = client.greeting().await;
    if !namespaces_allowed() {
        assert!(greeting.is_err(), "served without isolation");
        return;
    }
    let greeting = greeting.expect("greeting");
    assert_eq!(
        greeting.isolation,
        Some(NetworkIsolation::EmptyNetworkNamespace)
    );
    let devices = std::fs::read_to_string(format!("/proc/{}/net/dev", greeting.pid)).expect("dev");
    let names: Vec<&str> = devices
        .lines()
        .skip(2)
        .filter_map(|line| line.split(':').next().map(str::trim))
        .collect();
    assert_eq!(names, ["lo"]);
    let seen = client.observe(ObserveQuery { event: None }).await;
    assert!(seen.is_err(), "there is no desktop to see on this platform");
}

#[tokio::test]
async fn a_helper_that_was_killed_starts_again_only_after_a_pause() {
    if !namespaces_allowed() {
        return;
    }
    let client = helper();
    let first = client.greeting().await.expect("greeting").pid;
    let killed = Command::new("kill")
        .args(["-9", &first.to_string()])
        .status()
        .expect("kill");
    assert!(killed.success());
    while client.is_running().await {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let refused = client.status().await.expect_err("too early");
    assert!(refused.to_string().contains("starts again"), "{refused}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    let second = client.greeting().await.expect("greeting again").pid;
    assert_ne!(first, second);
}
