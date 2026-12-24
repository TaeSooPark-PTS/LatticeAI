//! Puts models away after a time without use, with a sweep that runs only while one is in memory.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_base::resource::{grid_wait, tasks, EcoScheduler, WorkClass};
use lattice_base::runtime::lock;

/// Something that holds models in memory between uses.
pub(super) trait Shelf: Send + Sync + 'static {
    /// Whether a sweep of this shelf is running.
    fn sweeping(&self) -> &Mutex<bool>;

    /// Puts away what has not been used for long enough and says whether anything is left.
    fn sweep_idle(&self) -> bool;
}

/// Starts the sweep if none runs. It looks on every tick of the shared clock and right after a
/// change of the power state, and ends once the shelf is empty or gone.
pub(super) fn sweep_while_resident<S: Shelf>(name: &'static str, shelf: &Arc<S>, period: Duration) {
    let mut sweeping = lock(shelf.sweeping());
    if *sweeping || tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    *sweeping = true;
    let shelf = Arc::downgrade(shelf);
    tasks::spawn_service(name, WorkClass::Maintenance, async move {
        let mut power = EcoScheduler::process().subscribe();
        loop {
            tokio::select! {
                () = grid_wait(period) => {}
                _ = power.changed() => {}
            }
            let Some(shelf) = shelf.upgrade() else {
                return;
            };
            let mut sweeping = lock(shelf.sweeping());
            if !shelf.sweep_idle() {
                *sweeping = false;
                return;
            }
        }
    });
}
