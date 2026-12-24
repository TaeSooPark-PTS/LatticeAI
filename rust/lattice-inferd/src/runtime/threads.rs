use std::io;
use std::thread::{Builder, JoinHandle};

use lattice_sys::qos::{set_current_thread_qos, ThreadQos};

fn spawn(
    name: &str,
    qos: ThreadQos,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    Builder::new().name(name.to_owned()).spawn(move || {
        let _ = set_current_thread_qos(qos);
        work();
    })
}

/// Starts a thread that the person waits for, like the one that listens for an interruption.
pub fn spawn_realtime(
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    spawn(name, ThreadQos::UserInteractive, work)
}

/// Starts a thread that prepares speech or text ahead of time.
pub fn spawn_worker(
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    spawn(name, ThreadQos::UserInitiated, work)
}
