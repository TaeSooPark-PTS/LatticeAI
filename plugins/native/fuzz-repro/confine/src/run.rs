//! Starting a confined program, watching its limits and collecting what it leaves.

use std::io::{Read, Write};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::platform::Process;
use crate::usage::{disk_full, exceeded, Usage};
use crate::{ConfineError, ConfineResult, Ending, Finished, Spec, Stop};

/// Time between two looks at what a program uses.
const LOOK: Duration = Duration::from_millis(5);
/// Looks at processor and memory between two looks at the disk.
const LOOKS_PER_DISK_CHECK: u32 = 10;

#[derive(Default)]
struct State {
    ended: bool,
    stop: Option<Stop>,
    peak: Usage,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes why the program is being stopped. The first reason stays.
    fn note(&self, stop: Stop) {
        self.lock().stop.get_or_insert(stop);
    }
}

/// A confined program that runs. Dropping it stops the program and everything it started.
pub struct Running {
    process: Arc<Process>,
    shared: Arc<Shared>,
    watcher: Option<JoinHandle<()>>,
    started: Instant,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

/// How a program ended and what it used.
#[derive(Debug, Clone, Copy)]
pub struct Closed {
    pub ending: Ending,
    pub stop: Option<Stop>,
    pub wall_ms: u64,
    pub cpu_ms: u64,
    pub peak_memory_kib: u64,
}

/// Starts a program inside the sandbox. Nothing starts when the sandbox cannot be enforced.
pub fn spawn(spec: &Spec) -> ConfineResult<Running> {
    let started = Instant::now();
    let (process, mut child) = Process::start(spec)?;
    let process = Arc::new(process);
    let shared = Arc::new(Shared::default());
    let watcher = {
        let (process, shared) = (Arc::clone(&process), Arc::clone(&shared));
        let (limits, folders) = (spec.limits, spec.write.clone());
        std::thread::Builder::new()
            .name("confine-watch".into())
            .spawn(move || {
                let mut looks = 0;
                let mut state = shared.lock();
                while !state.ended {
                    drop(state);
                    let usage = process.usage();
                    let wall_ms = millis(started.elapsed());
                    looks += 1;
                    let stop = exceeded(usage, wall_ms, &limits).or_else(|| {
                        (looks % LOOKS_PER_DISK_CHECK == 0 && disk_full(&folders, limits.disk_mib))
                            .then_some(Stop::Disk)
                    });
                    state = shared.lock();
                    state.peak.cpu_ms = state.peak.cpu_ms.max(usage.cpu_ms);
                    state.peak.memory_kib = state.peak.memory_kib.max(usage.memory_kib);
                    if let Some(stop) = stop {
                        if !state.ended {
                            state.stop.get_or_insert(stop);
                            process.kill();
                        }
                    }
                    if !state.ended {
                        state = shared
                            .changed
                            .wait_timeout(state, LOOK)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0;
                    }
                }
            })
    };
    let mut running = Running {
        stdin: child.stdin.take(),
        stdout: child.stdout.take(),
        stderr: child.stderr.take(),
        process,
        shared,
        watcher: None,
        started,
    };
    match watcher {
        Ok(handle) => {
            running.watcher = Some(handle);
            Ok(running)
        }
        Err(error) => {
            running.process.kill();
            drop(running.close());
            Err(ConfineError::Io(error))
        }
    }
}

impl Running {
    /// Number of the started process.
    pub fn id(&self) -> u32 {
        self.process.id()
    }

    /// Numbers of every process in the run, the first one included.
    pub fn members(&self) -> Vec<u32> {
        self.process.members()
    }

    /// Whether the first process has ended.
    pub fn has_ended(&self) -> bool {
        self.process.has_ended()
    }

    /// The limit that stopped the run so far.
    pub fn stopped_by(&self) -> Option<Stop> {
        self.shared.lock().stop
    }

    /// Stops the program and everything it started.
    pub fn stop(&self, reason: Stop) {
        self.shared.note(reason);
        self.process.kill();
    }

    /// Waits for the program to end, then stops whatever it left running.
    pub fn wait(mut self) -> ConfineResult<Closed> {
        self.close()
    }

    fn close(&mut self) -> ConfineResult<Closed> {
        let last = self.process.wait_and_clear().map_err(ConfineError::Io)?;
        let wall_ms = millis(self.started.elapsed());
        let mut state = self.shared.lock();
        state.ended = true;
        let closed = Closed {
            ending: last.ending,
            stop: state.stop.or(last.stop),
            wall_ms,
            cpu_ms: last.cpu_ms.max(state.peak.cpu_ms),
            peak_memory_kib: last.memory_kib.max(state.peak.memory_kib),
        };
        drop(state);
        self.shared.changed.notify_all();
        if let Some(watcher) = self.watcher.take() {
            drop(watcher.join());
        }
        Ok(closed)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.watcher.is_some() {
            self.process.kill();
            drop(self.close());
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Runs a program to its end.
pub fn run(spec: &Spec) -> ConfineResult<Finished> {
    run_with(spec, &|| false)
}

/// Runs a program to its end, or until `cancelled` answers true.
pub fn run_with(spec: &Spec, cancelled: &dyn Fn() -> bool) -> ConfineResult<Finished> {
    let mut running = spawn(spec)?;
    let stdin = running.stdin.take();
    let stdout = running.stdout.take();
    let stderr = running.stderr.take();
    let limit = spec.limits.output_bytes;
    let (process, shared) = (Arc::clone(&running.process), Arc::clone(&running.shared));
    let flood = move || {
        shared.note(Stop::Output);
        process.kill();
    };
    std::thread::scope(|scope| {
        let flood = &flood;
        if let Some(mut stdin) = stdin {
            scope.spawn(move || {
                // WHY: a program may end without reading its input, and that is no failure.
                drop(stdin.write_all(&spec.stdin));
            });
        }
        let out = scope.spawn(move || collect(stdout, limit, flood));
        let err = scope.spawn(move || collect(stderr, limit, flood));
        while !running.process.wait_for(Duration::from_millis(100)) {
            if cancelled() {
                running.stop(Stop::Cancelled);
            }
        }
        let closed = running.wait()?;
        Ok(Finished {
            ending: closed.ending,
            stop: closed.stop,
            stdout: out.join().unwrap_or_default(),
            stderr: err.join().unwrap_or_default(),
            wall_ms: closed.wall_ms,
            cpu_ms: closed.cpu_ms,
            peak_memory_kib: closed.peak_memory_kib,
        })
    })
}

/// Reads a stream to its end and keeps the first `limit` bytes. Calls `flood` once there is more.
fn collect(stream: Option<impl Read>, limit: usize, flood: &dyn Fn()) -> Vec<u8> {
    let mut kept = Vec::new();
    let Some(mut stream) = stream else {
        return kept;
    };
    let mut chunk = vec![0_u8; 16 * 1024];
    let mut flooded = false;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return kept,
            Ok(count) => {
                let room = limit.saturating_sub(kept.len()).min(count);
                kept.extend_from_slice(&chunk[..room]);
                if room < count && !flooded {
                    flooded = true;
                    flood();
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return kept,
        }
    }
}
