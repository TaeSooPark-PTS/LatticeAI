//! A moving preview that never falls behind: only the newest frame waits, older ones are left out.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::Serialize;
use serde_json::json;

use crate::picture::Picture;
use crate::video::Video;

const LOOK: Duration = Duration::from_millis(20);

struct Slot<T> {
    newest: Option<T>,
    closed: bool,
    stopped: bool,
    replaced: u64,
}

/// A place for one value. A newer value takes the place of one that nobody has fetched yet.
pub struct Newest<T> {
    slot: Mutex<Slot<T>>,
    changed: Condvar,
}

impl<T> Default for Newest<T> {
    fn default() -> Self {
        Self {
            slot: Mutex::new(Slot {
                newest: None,
                closed: false,
                stopped: false,
                replaced: 0,
            }),
            changed: Condvar::new(),
        }
    }
}

impl<T> Newest<T> {
    fn lock(&self) -> MutexGuard<'_, Slot<T>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts a value in. Never waits.
    pub fn put(&self, value: T) {
        let mut slot = self.lock();
        if slot.newest.replace(value).is_some() {
            slot.replaced += 1;
        }
        self.changed.notify_all();
    }

    /// No more values follow.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// The reader wants no more values.
    pub fn stop(&self) {
        self.lock().stopped = true;
        self.changed.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        self.lock().stopped
    }

    /// Waits for a value, at most until `patience` is over. The second part tells that none follow.
    pub fn take(&self, patience: Duration) -> (Option<T>, bool) {
        let mut slot = self.lock();
        if slot.newest.is_none() && !slot.closed {
            slot = self
                .changed
                .wait_timeout(slot, patience)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let value = slot.newest.take();
        (value, slot.closed)
    }

    /// Values that were left out.
    pub fn replaced(&self) -> u64 {
        self.lock().replaced
    }

    /// Waits until a time has come or the reader stops.
    fn wait_until(&self, due: Instant) {
        let mut slot = self.lock();
        while !slot.stopped {
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            slot = self
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// How a preview went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Played {
    pub first_frame: u64,
    /// Frames that lie in the asked time.
    pub frames: u64,
    pub shown: u64,
    pub skipped: u64,
    /// Longest time between the moment a frame belonged on the screen and the moment it was sent.
    pub longest_lag_ms: u64,
    /// Older frames that waited behind a newer one. Always 0.
    pub backlog: u64,
}

fn stopped() -> PackError {
    PackError::new(ErrorCode::Cancelled, "stopped")
}

/// Plays part of the video at its own speed and sends each frame as the event `frame`.
pub fn play(
    host: &dyn Host,
    video: &mut Video,
    start: u64,
    end: u64,
    most: usize,
) -> PackResult<Played> {
    let newest: Newest<(u64, Instant, Picture)> = Newest::default();
    let frames = video.frames.clone();
    let mut played = Played {
        first_frame: start,
        frames: end - start,
        shown: 0,
        skipped: 0,
        longest_lag_ms: 0,
        backlog: 0,
    };
    std::thread::scope(|scope| -> PackResult<()> {
        let (place, clock) = (&newest, &frames);
        let decoding = std::thread::Builder::new()
            .name("video-preview".into())
            .spawn_scoped(scope, move || {
                let check = || {
                    if place.is_stopped() {
                        Err(stopped())
                    } else {
                        Ok(())
                    }
                };
                let mut began = None;
                let done = video.play(&check, start..end, most, |number, picture| {
                    let began = *began.get_or_insert_with(Instant::now);
                    let after = clock.begins_us(number) - clock.begins_us(start);
                    let due = began + Duration::from_micros(after.unsigned_abs());
                    place.wait_until(due);
                    place.put((number, due, picture));
                    Ok(!place.is_stopped())
                });
                place.close();
                done
            })
            .map_err(|error| PackError::internal(error.to_string()))?;
        let shown = show(host, &newest, &frames, &mut played);
        newest.stop();
        let decoded = decoding
            .join()
            .unwrap_or_else(|_| Err(PackError::internal("the preview stopped unexpectedly")));
        shown.and(decoded)
    })?;
    played.skipped = newest.replaced();
    Ok(played)
}

fn show(
    host: &dyn Host,
    newest: &Newest<(u64, Instant, Picture)>,
    frames: &crate::clock::Frames,
    played: &mut Played,
) -> PackResult<()> {
    loop {
        if host.cancelled() {
            return Err(stopped());
        }
        let (value, last) = newest.take(LOOK);
        if let Some((number, due, picture)) = value {
            let lag = due.elapsed().as_millis();
            played.longest_lag_ms = played
                .longest_lag_ms
                .max(u64::try_from(lag).unwrap_or(u64::MAX));
            host.emit(
                "frame",
                &json!({
                    "frame": number,
                    "pts": frames.pts(number),
                    "ms": frames.begins_ms(number),
                    "width": picture.width,
                    "height": picture.height,
                    "png": STANDARD.encode(picture.png()?),
                }),
            )?;
            played.shown += 1;
        } else if last {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_value_waits() {
        let place = Newest::default();
        for value in 1..=5 {
            place.put(value);
        }
        assert_eq!(place.take(LOOK), (Some(5), false));
        assert_eq!(place.take(Duration::ZERO), (None, false));
        assert_eq!(place.replaced(), 4);
        place.put(6);
        place.close();
        assert_eq!(place.take(LOOK), (Some(6), true));
        assert_eq!(place.take(LOOK), (None, true));
    }
}
