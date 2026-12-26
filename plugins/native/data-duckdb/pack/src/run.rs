//! Runs a query so that the caller can stop it.

use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

use data_parquet::error::stopped;
use duckdb::Connection;
use lattice_pack_sdk::{Host, PackError, PackResult};

use crate::failure::Failure;

/// How often a running query is checked for a wish to stop.
const POLL: Duration = Duration::from_millis(25);

/// Does `work` on another thread while this one listens for a wish to stop. A stopped query ends
/// at the next point where DuckDB looks, which is within one vector of rows.
pub fn run<T: Send>(
    host: &dyn Host,
    connection: &mut Connection,
    work: impl FnOnce(&Connection) -> Result<T, Failure> + Send,
) -> PackResult<T> {
    if host.cancelled() {
        return Err(stopped());
    }
    let handle = connection.interrupt_handle();
    let (sender, result) = channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let connection: &mut Connection = connection;
            drop(sender.send(work(connection)));
        });
        let mut asked = false;
        loop {
            match result.recv_timeout(POLL) {
                Ok(_) if asked => return Err(stopped()),
                Ok(answer) => return answer.map_err(PackError::from),
                Err(RecvTimeoutError::Timeout) => {
                    if asked || host.cancelled() {
                        asked = true;
                        handle.interrupt();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(PackError::internal("the query ended without an answer"));
                }
            }
        }
    })
}
