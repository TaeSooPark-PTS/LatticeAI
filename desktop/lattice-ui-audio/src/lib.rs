//! The microphone and the speaker of a conversation.
//!
//! On macOS the voice unit of the system opens both and removes the echo, which allows free
//! listening. Everywhere else, and when that unit does not work, `cpal` opens them as they are.

mod devices;
mod pcm;
#[cfg(target_os = "macos")]
mod unit;

use std::sync::{Arc, Mutex, PoisonError};

use lattice_ui_core::voice::{Cancellation, Input, NoSound, Sound, Speaker};
use tokio::sync::{mpsc, oneshot};

use pcm::Queue;

/// Pieces that may wait, which is one second. Newer ones are lost after that.
const PIECES: usize = 100;

type Shared = Arc<Mutex<Queue>>;

fn with<T>(queue: &Shared, change: impl FnOnce(&mut Queue) -> T) -> T {
    change(&mut queue.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Devices that run until this is dropped.
struct Opened {
    cancellation: Cancellation,
    /// Samples in a second of the speaker, if there is one.
    rate: Option<u32>,
    _running: Box<dyn std::any::Any>,
}

struct Player {
    queue: Shared,
    rate: u32,
}

impl Speaker for Player {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn play(&self, samples: &[i16]) {
        with(&self.queue, |queue| queue.push(samples));
    }

    fn cut(&self) {
        with(&self.queue, Queue::clear);
    }

    fn hold(&self, held: bool) {
        with(&self.queue, |queue| queue.hold(held));
    }
}

/// Opens the devices of the system. This is where the system asks the person for permission.
///
/// They live on a thread of their own, because opening them can take as long as that answer.
/// The thread ends when the receiver of the sound is dropped.
pub async fn open() -> Result<Sound, NoSound> {
    let (ready, opened) = oneshot::channel();
    let thread = std::thread::Builder::new().name("sound".into());
    let started = thread.spawn(move || {
        let (pieces, input) = mpsc::channel(PIECES);
        let queue = Shared::default();
        let devices = match devices(&pieces, &queue) {
            Ok(devices) => devices,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let speaker = devices
            .rate
            .map(|rate| Box::new(Player { queue, rate }) as Box<dyn Speaker>);
        let sound = Sound {
            input,
            cancellation: devices.cancellation,
            speaker,
        };
        if ready.send(Ok(sound)).is_ok() {
            wait(&pieces);
        }
        drop(devices);
    });
    started.map_err(|error| NoSound::Failed(error.to_string()))?;
    opened
        .await
        .unwrap_or_else(|_| Err(NoSound::Failed("the sound thread ended".into())))
}

/// Returns when nobody listens any more.
fn wait(pieces: &mpsc::Sender<Input>) {
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    if let Ok(runtime) = runtime {
        runtime.block_on(pieces.closed());
    }
}

fn devices(pieces: &mpsc::Sender<Input>, queue: &Shared) -> Result<Opened, NoSound> {
    #[cfg(target_os = "macos")]
    if let Ok(opened) = unit::open(pieces, queue) {
        return Ok(opened);
    }
    devices::open(pieces, queue)
}
