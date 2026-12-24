//! Drives the speech process over its pipes, with stand-ins for the models.

use std::io::{PipeReader, PipeWriter, Read, Write};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_inferd::asr::Recognizer;
use lattice_inferd::daemon::{serve, HeardModel, Limits, SpeechEngines};
use lattice_inferd::tts::Synthesizer;
use lattice_inferd::vad::{LevelDetector, SpeechDetector};
use lattice_ipc_proto::{decode_frame, encode_frame};
use serde_json::{json, Value};

const PATIENCE: Duration = Duration::from_secs(20);

struct Words;

impl Recognizer for Words {
    fn longest(&self) -> usize {
        160_000
    }

    fn transcribe(&mut self, _: &[f32]) -> HarnessResult<String> {
        Ok("멈춰!".into())
    }
}

/// Half a second of sound for every sentence.
struct Tone;

impl Synthesizer for Tone {
    fn rate(&self) -> u32 {
        16_000
    }

    fn synthesize(
        &mut self,
        _: &str,
        _: &str,
        _: &dyn Fn() -> bool,
    ) -> HarnessResult<Option<Vec<f32>>> {
        Ok(Some(vec![0.4; 8_000]))
    }
}

struct Stubs;

impl SpeechEngines for Stubs {
    fn models(&self) -> Vec<HeardModel> {
        Vec::new()
    }

    fn detectors(&self, _: &str, count: usize) -> HarnessResult<Vec<Box<dyn SpeechDetector>>> {
        Ok((0..count)
            .map(|_| Box::new(LevelDetector::new(512, 40.0)) as Box<dyn SpeechDetector>)
            .collect())
    }

    fn recognizer(&self, _: &str) -> HarnessResult<Box<dyn Recognizer>> {
        Ok(Box::new(Words))
    }

    fn synthesizer(&self, model: &str, _: usize) -> HarnessResult<Box<dyn Synthesizer>> {
        match model {
            "tone" => Ok(Box::new(Tone)),
            _ => Err(HarnessError::unsupported("no such voice")),
        }
    }
}

struct Host {
    input: Option<PipeWriter>,
    frames: mpsc::Receiver<Value>,
    process: JoinHandle<HarnessResult<()>>,
}

fn pump(mut output: PipeReader, sender: &mpsc::Sender<Value>) {
    let mut waiting = Vec::new();
    let mut chunk = [0_u8; 4_096];
    while let Ok(count @ 1..) = output.read(&mut chunk) {
        waiting.extend_from_slice(&chunk[..count]);
        while let Ok(Some((frame, used))) = decode_frame::<Value>(&waiting) {
            waiting.drain(..used);
            let _ = sender.send(frame);
        }
    }
}

impl Host {
    fn start(limits: Limits) -> Self {
        let (theirs, input) = std::io::pipe().expect("pipe");
        let (output, ours) = std::io::pipe().expect("pipe");
        let (sender, frames) = mpsc::channel();
        std::thread::spawn(move || pump(output, &sender));
        let process = std::thread::spawn(move || serve(theirs, ours, Arc::new(Stubs), limits));
        Self {
            input: Some(input),
            frames,
            process,
        }
    }

    fn send(&mut self, frame: &Value) {
        let frame = encode_frame(frame).expect("frame");
        let input = self.input.as_mut().expect("open");
        input.write_all(&frame).expect("write");
    }

    fn call(&mut self, id: u64, method: &str, params: &Value) {
        self.send(&json!({"id": id, "method": method, "params": params}));
    }

    /// Collects frames until one satisfies `last`.
    fn until(&self, last: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let frame = self
                .frames
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|_| panic!("nothing more after {:?}", seen.last()));
            let done = last(&frame);
            seen.push(frame);
            if done {
                return seen;
            }
        }
    }

    fn answer(&self, id: u64) -> Value {
        self.until(|frame| frame["id"] == id)
            .pop()
            .unwrap_or_default()
    }

    fn close(mut self) -> HarnessResult<()> {
        self.input.take();
        self.process.join().expect("process")
    }
}

fn speak(answer: &str, grant: &str, text: &str, model: &str) -> Value {
    json!({
        "domain": "home", "synthesizer": model, "answer": answer, "grant": grant,
        "text": text, "language": "en", "rate": 16_000,
    })
}

fn sound(level: i16, frames: usize) -> Value {
    let bytes: Vec<u8> = vec![level; 160 * frames]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    let pcm = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
    json!({"method": "sound", "params": {"pcm": pcm}})
}

fn event(name: &'static str) -> impl Fn(&Value) -> bool {
    move |frame| frame["event"] == name
}

#[test]
fn requests_are_answered_and_mistakes_are_named() {
    let mut host = Host::start(Limits::default());
    host.call(1, "hello", &json!({}));
    assert_eq!(host.answer(1)["result"]["protocol"], 1);
    host.call(2, "fly", &Value::Null);
    let error = host.answer(2)["error"].to_string();
    assert!(error.contains("no method fly"), "{error}");
    host.call(3, "speak", &json!({"text": "hi"}));
    assert!(host.answer(3)["error"]
        .to_string()
        .contains("wrong parameters"));
    host.call(4, "talk_key", &json!({"down": true}));
    assert!(host.answer(4)["error"]
        .to_string()
        .contains("nothing listens"));
    host.call(5, "speak", &speak("a", "g", "One. Two.", "none"));
    assert_eq!(host.answer(5)["result"]["sentences"], json!(["a#0", "a#1"]));
    let revoked = host.until(event("revoke")).pop().unwrap_or_default();
    assert!(revoked["reason"].to_string().contains("no such voice"));
    assert_eq!(revoked["receipts"][1]["disclosure"], "withheld");
    host.close().expect("clean end");
}

#[test]
fn a_broken_frame_ends_the_process() {
    let mut host = Host::start(Limits::default());
    let input = host.input.as_mut().expect("open");
    input.write_all(&[0, 0, 0, 2, b'{', b'x']).expect("write");
    let process = host.process;
    assert!(process.join().expect("process").is_err());
}

#[test]
fn an_answer_is_heard_and_a_revoked_one_is_not() {
    let mut host = Host::start(Limits::default());
    host.call(1, "speak", &speak("a", "g1", "One.", "tone"));
    let seen = host.until(event("spoken"));
    let frames = seen
        .iter()
        .filter(|frame| frame["event"] == "sound")
        .count();
    assert!((50..=52).contains(&frames), "{frames}");
    let receipt = &seen.last().expect("spoken")["receipts"][0];
    assert_eq!(receipt["id"], "a#0");
    assert_eq!(receipt["heard_ms"], 500);
    host.call(2, "speak", &speak("b", "g2", "One. Two. Three.", "tone"));
    host.until(event("sound"));
    host.call(
        3,
        "revoke",
        &json!({"grant": "g2", "reason": "scope_revoked"}),
    );
    let answer = host.answer(3);
    let receipts = &answer["result"]["receipts"];
    assert_eq!(receipts[0]["disclosure"], "disclosed_irrevocable");
    assert_eq!(receipts[2]["disclosure"], "withheld");
    host.call(4, "speak", &speak("c", "g2", "Four.", "tone"));
    let seen = host.until(event("revoke"));
    assert!(seen.iter().all(|frame| frame["event"] != "sound"));
    assert_eq!(seen.last().expect("revoke")["reason"], "grant_revoked");
    host.call(5, "speak", &speak("d", "g3", "Five.", "tone"));
    host.until(event("spoken"));
    host.close().expect("clean end");
}

#[test]
fn talking_cuts_the_answer_off_and_is_written_down() {
    let mut host = Host::start(Limits::default());
    host.call(
        1,
        "listen",
        &json!({"domain": "home", "activity": "vad", "recognizer": "asr", "echo": "system"}),
    );
    assert_eq!(host.answer(1)["result"], Value::Null);
    host.call(2, "speak", &speak("a", "g", "One. Two. Three.", "tone"));
    host.until(event("sound"));
    host.send(&sound(0, 50));
    host.send(&sound(8_000, 40));
    let seen = host.until(event("revoke"));
    let started = seen
        .iter()
        .find(|frame| frame["event"] == "speech_started")
        .expect("started");
    assert_eq!(seen.last().expect("revoke")["reason"], "barge_in");
    std::thread::sleep(Duration::from_millis(100));
    host.send(&sound(0, 80));
    let segment = host.until(event("segment")).pop().unwrap_or_default();
    assert_eq!(segment["text"], "멈춰!");
    assert!(segment["command"].to_string().contains("stop"), "{segment}");
    let abort = started["abort_epoch"].clone();
    host.call(3, "release", &json!({"abort_epoch": abort}));
    assert_eq!(host.answer(3)["result"]["released"], true);
    host.call(4, "deafen", &Value::Null);
    assert_eq!(host.answer(4)["result"], Value::Null);
    host.close().expect("clean end");
}

#[test]
fn the_process_ends_after_a_time_without_work() {
    let limits = Limits {
        model: Duration::from_millis(100),
        process: Duration::from_millis(400),
    };
    let begun = Instant::now();
    let mut host = Host::start(limits);
    host.call(1, "speak", &speak("a", "g", "One. Two.", "tone"));
    host.until(event("spoken"));
    let process = host.process;
    process.join().expect("process").expect("clean end");
    let lived = begun.elapsed();
    assert!(lived >= Duration::from_millis(1_300), "{lived:?}");
    assert!(lived < Duration::from_secs(6), "{lived:?}");
}
