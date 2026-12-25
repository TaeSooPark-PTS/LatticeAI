//! The tests of one file share a process, and with it the policy epoch that every run is held to.
//! A change of accounts in one test ends the runs of the others, so they take turns. A test that
//! holds an answer to a time takes one too, or it would measure the work of the others.

use tokio::sync::{Mutex, MutexGuard};

static TURN: Mutex<()> = Mutex::const_new(());

/// The turn of a test. It ends when the guard is dropped.
pub async fn take() -> MutexGuard<'static, ()> {
    TURN.lock().await
}
