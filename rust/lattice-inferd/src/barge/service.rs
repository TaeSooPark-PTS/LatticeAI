use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};

use super::listener::{BargeEvent, BargeIn};
use crate::audio::{pcm_ring, PcmReader, PcmWriter, SPEECH_FRAME};
use crate::runtime::spawn_realtime;

/// Frames that wait for the listener before new ones are dropped, 1 s.
const QUEUE_FRAMES: usize = 100;
/// Frames kept from before speech was noticed, so that its first syllable is not lost, 400 ms.
const PREROLL_FRAMES: usize = 40;
/// How long the listener sleeps when nobody wakes it.
const IDLE_WAIT: Duration = Duration::from_millis(20);

/// What the listener passes on, in the order in which it happened.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard<'a> {
    Event(BargeEvent),
    /// 16 kHz sound of the person who is speaking, from shortly before the start was noticed.
    Speech(&'a [i16]),
    /// The detector failed. The voice was silenced and nothing more will be heard.
    Failed(String),
}

#[derive(Debug, Default)]
struct Shared {
    stopping: AtomicBool,
    talk_key: AtomicBool,
    dropped: AtomicU64,
}

/// The input end, called by the audio device with 16 kHz sound.
///
/// [`Capture::accept`] never allocates, locks or waits, so it may run on a real-time thread.
#[derive(Debug)]
pub struct Capture {
    ring: PcmWriter,
    frame: [i16; SPEECH_FRAME],
    filled: usize,
    shared: Arc<Shared>,
    listener: Thread,
}

impl Capture {
    pub fn accept(&mut self, samples: &[i16]) {
        for sample in samples {
            if let Some(cell) = self.frame.get_mut(self.filled) {
                *cell = *sample;
                self.filled += 1;
            }
            if self.filled == SPEECH_FRAME {
                self.filled = 0;
                if self.ring.push(0, 0, &self.frame).is_err() {
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        self.listener.unpark();
    }

    /// Frames lost because the listener could not keep up.
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }
}

/// The thread that listens. It ends when this is dropped.
#[derive(Debug)]
pub struct Listener {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    /// Starts to listen. `sink` runs on the listening thread and must return quickly.
    pub fn start(
        barge: BargeIn,
        sink: impl FnMut(Heard<'_>) + Send + 'static,
    ) -> HarnessResult<(Self, Capture)> {
        let (writer, reader) = pcm_ring(QUEUE_FRAMES, SPEECH_FRAME);
        let shared = Arc::new(Shared::default());
        let work = Work {
            barge,
            reader,
            shared: shared.clone(),
            preroll: VecDeque::with_capacity(PREROLL_FRAMES),
            sink: Box::new(sink),
        };
        let thread = spawn_realtime("lattice-listen", move || work.run())
            .map_err(|error| HarnessError::internal(format!("listening thread: {error}")))?;
        let capture = Capture {
            ring: writer,
            frame: [0; SPEECH_FRAME],
            filled: 0,
            shared: shared.clone(),
            listener: thread.thread().clone(),
        };
        let listener = Self {
            shared,
            thread: Some(thread),
        };
        Ok((listener, capture))
    }

    /// Reports the talk key.
    pub fn talk_key(&self, down: bool) {
        self.shared.talk_key.store(down, Ordering::SeqCst);
        self.wake();
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Work {
    barge: BargeIn,
    reader: PcmReader,
    shared: Arc<Shared>,
    preroll: VecDeque<[i16; SPEECH_FRAME]>,
    sink: Box<dyn FnMut(Heard<'_>) + Send>,
}

impl Work {
    fn run(mut self) {
        while !self.shared.stopping.load(Ordering::SeqCst) {
            if let Some(event) = self
                .barge
                .talk_key(self.shared.talk_key.load(Ordering::SeqCst))
            {
                self.notice(event);
            }
            let mut frame = [0_i16; SPEECH_FRAME];
            if self.reader.pop(&mut frame).is_none() {
                std::thread::park_timeout(IDLE_WAIT);
                continue;
            }
            if let Err(error) = self.hear(&frame) {
                self.barge.interrupter().interrupt();
                (self.sink)(Heard::Failed(error.to_string()));
                return;
            }
        }
        if let Some(event) = self.barge.rest() {
            self.notice(event);
        }
    }

    fn hear(&mut self, frame: &[i16; SPEECH_FRAME]) -> HarnessResult<()> {
        let speaking = self.barge.speaking();
        let event = self.barge.accept(frame)?;
        if speaking {
            (self.sink)(Heard::Speech(frame));
        } else {
            if self.preroll.len() == PREROLL_FRAMES {
                self.preroll.pop_front();
            }
            self.preroll.push_back(*frame);
        }
        if let Some(event) = event {
            self.notice(event);
        }
        Ok(())
    }

    fn notice(&mut self, event: BargeEvent) {
        (self.sink)(Heard::Event(event));
        if matches!(event, BargeEvent::SpeechStarted { .. }) {
            for frame in self.preroll.drain(..) {
                (self.sink)(Heard::Speech(&frame));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::super::{BargeConfig, EchoControl, Interrupter};
    use super::*;
    use crate::vad::{LevelDetector, SpeechDetector};

    struct Broken;

    impl SpeechDetector for Broken {
        fn window(&self) -> usize {
            160
        }

        fn probability(&mut self, _: &[f32]) -> HarnessResult<f32> {
            Err(HarnessError::internal("broken"))
        }

        fn reset(&mut self) {}
    }

    fn start(
        echo: EchoControl,
        detector: impl Fn() -> Box<dyn SpeechDetector>,
    ) -> (
        Listener,
        Capture,
        Interrupter,
        mpsc::Receiver<(String, usize)>,
    ) {
        let interrupter = Interrupter::default();
        let barge = BargeIn::new(BargeConfig::default(), echo, interrupter.clone(), || {
            Ok(detector())
        })
        .expect("barge");
        let (sender, receiver) = mpsc::channel();
        let (listener, capture) = Listener::start(barge, move |heard| {
            let line = match heard {
                Heard::Event(BargeEvent::SpeechStarted { .. }) => ("start".into(), 0),
                Heard::Event(BargeEvent::SpeechEnded { .. }) => ("end".into(), 0),
                Heard::Event(
                    BargeEvent::SpeechSuspected { .. } | BargeEvent::SpeechDismissed { .. },
                ) => return,
                Heard::Speech(samples) => ("speech".into(), samples.len()),
                Heard::Failed(reason) => (reason, 0),
            };
            let _ = sender.send(line);
        })
        .expect("listener");
        (listener, capture, interrupter, receiver)
    }

    fn collect(receiver: &mpsc::Receiver<(String, usize)>, last: &str) -> Vec<(String, usize)> {
        let mut lines = Vec::new();
        while let Ok(line) = receiver.recv_timeout(Duration::from_secs(10)) {
            let done = line.0.contains(last);
            lines.push(line);
            if done {
                break;
            }
        }
        lines
    }

    #[test]
    fn speech_arrives_with_the_sound_from_before_it_was_noticed() {
        let (_listener, mut capture, interrupter, receiver) = start(EchoControl::System, || {
            Box::new(LevelDetector::new(512, 40.0))
        });
        for level in [0_i16, 8_000, 0] {
            for _ in 0..70 {
                capture.accept(&[level; 160]);
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        let lines = collect(&receiver, "end");
        assert_eq!(lines.first().map(|line| line.0.as_str()), Some("start"));
        assert_eq!(lines.last().map(|line| line.0.as_str()), Some("end"));
        let samples: usize = lines.iter().map(|line| line.1).sum();
        assert!(samples > 70 * 160 + 30 * 160, "{samples}");
        assert_eq!(interrupter.audio.current(), 1);
        assert_eq!(capture.dropped(), 0);
    }

    #[test]
    fn the_talk_key_works_without_any_sound() {
        let (listener, _capture, interrupter, receiver) = start(EchoControl::PushToTalk, || {
            Box::new(LevelDetector::new(512, 40.0))
        });
        listener.talk_key(true);
        assert_eq!(collect(&receiver, "start").len(), 1);
        assert!(interrupter.actions.held());
        listener.talk_key(false);
        assert_eq!(collect(&receiver, "end").len(), 1);
    }

    #[test]
    fn a_broken_detector_silences_the_voice_and_says_so() {
        let (_listener, mut capture, interrupter, receiver) =
            start(EchoControl::System, || Box::new(Broken));
        capture.accept(&[0; 160]);
        assert!(collect(&receiver, "broken")
            .last()
            .is_some_and(|line| line.0.contains("broken")));
        assert_eq!(interrupter.audio.current(), 1);
        assert!(interrupter.actions.held());
    }
}
