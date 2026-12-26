use std::io::Write;
use std::sync::mpsc;
use std::thread::JoinHandle;

use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_ipc_proto::encode_frame;
use serde::Serialize;

use super::wire::{Answer, Event, Notice};
use crate::runtime::spawn_worker;

/// Frames that wait for the host to read them.
const QUEUE: usize = 1_024;

/// Sends frames to the host from any thread, in the order in which they are given.
#[derive(Clone)]
pub(super) struct Outbox(mpsc::SyncSender<Vec<u8>>);

impl Outbox {
    /// Starts the thread that writes. It ends when the last sender is gone or the host no
    /// longer reads.
    pub fn start(mut output: impl Write + Send + 'static) -> HarnessResult<(Self, JoinHandle<()>)> {
        let (sender, frames) = mpsc::sync_channel::<Vec<u8>>(QUEUE);
        let thread = spawn_worker("lattice-write", move || {
            for frame in frames {
                if output
                    .write_all(&frame)
                    .and_then(|()| output.flush())
                    .is_err()
                {
                    return;
                }
            }
        })
        .map_err(|error| HarnessError::internal(format!("writing thread: {error}")))?;
        Ok((Self(sender), thread))
    }

    fn send(&self, value: &impl Serialize, wait: bool) -> HarnessResult<()> {
        let frame = encode_frame(value)?;
        if wait {
            let _ = self.0.send(frame);
        } else {
            let _ = self.0.try_send(frame);
        }
        Ok(())
    }

    pub fn answer(&self, id: Option<u64>, result: HarnessResult<serde_json::Value>) {
        let Some(id) = id else {
            return;
        };
        let answer = match result {
            Ok(result) => Answer::Result { id, result },
            Err(error) => Answer::Error {
                id,
                error: error.to_string(),
            },
        };
        if let Err(error) = self.send(&answer, true) {
            let error = error.to_string();
            let _ = self.send(&Answer::Error { id, error }, true);
        }
    }

    pub fn tell(&self, notice: Notice) {
        if let Err(error) = self.send(&Event::Notice(notice), true) {
            let failed = Notice::Failed {
                what: "send".into(),
                reason: error.to_string(),
            };
            let _ = self.send(&Event::Notice(failed), true);
        }
    }

    /// Never waits, so that listening and playing go on when the host is slow.
    pub fn hurry(&self, event: &Event) {
        let _ = self.send(event, false);
    }
}
