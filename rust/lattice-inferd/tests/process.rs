//! Runs the real speech process with the real models. `LATTICE_SPEECH_MODELS` names the
//! folder of models and `LATTICE_SPEECH_SAMPLES` the one that holds `beckett.wav`.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine;
use lattice_inferd::audio::{read_wav, resample};
use lattice_ipc_proto::{decode_frame, encode_frame};
use serde_json::{json, Value};

fn folder(name: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set")))
}

#[test]
#[ignore = "needs the speech models; run with --nocapture"]
fn the_process_speaks_stops_and_listens() {
    let mut process = Command::new(env!("CARGO_BIN_EXE_lattice-inferd"))
        .arg("--models")
        .arg(folder("LATTICE_SPEECH_MODELS"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("process");
    let mut input = process.stdin.take().expect("input");
    let mut output = process.stdout.take().expect("output");
    let (sender, frames) = mpsc::channel();
    std::thread::spawn(move || {
        let mut waiting = Vec::new();
        let mut chunk = vec![0_u8; 65_536];
        while let Ok(count @ 1..) = output.read(&mut chunk) {
            waiting.extend_from_slice(&chunk[..count]);
            while let Ok(Some((frame, used))) = decode_frame::<Value>(&waiting) {
                waiting.drain(..used);
                let _ = sender.send((Instant::now(), frame));
            }
        }
    });
    let mut send = |frame: Value| {
        let frame = encode_frame(&frame).expect("frame");
        input.write_all(&frame).expect("write");
    };
    let until = |last: &dyn Fn(&Value) -> bool| {
        let mut seen = Vec::new();
        loop {
            let (at, frame) = frames
                .recv_timeout(Duration::from_secs(60))
                .expect("a frame");
            let done = last(&frame);
            seen.push((at, frame));
            if done {
                return seen;
            }
        }
    };
    send(json!({"id": 1, "method": "models"}));
    let models = until(&|frame| frame["id"] == 1).pop().expect("models").1;
    let models = models["result"].as_array().expect("list").clone();
    assert!(models.iter().all(|model| model["installed"] == true));
    let begun = Instant::now();
    for (round, text) in [
        "이 문장은 권한이 취소되면 중간에 멈춥니다. 다음 문장은 들리지 않아야 합니다.",
        "This answer stops when the permission is taken away. Nobody hears the rest of it.",
        "회의는 내일 아침 아홉 시에 시작합니다. 장소는 작은 회의실입니다.",
    ]
    .into_iter()
    .enumerate()
    {
        let grant = format!("grant-{round}");
        send(json!({"method": "speak", "params": {
            "domain": "home", "synthesizer": "supertonic-3-int8", "answer": "a",
            "grant": grant, "text": text, "language": "en", "rate": 48_000,
        }}));
        until(&|frame| frame["event"] == "sound");
        std::thread::sleep(Duration::from_millis(700));
        let revoked = Instant::now();
        send(json!({"id": 2, "method": "revoke",
            "params": {"grant": grant, "reason": "scope_revoked"}}));
        let mut seen = until(&|frame| frame["id"] == 2);
        let answer = seen.last().expect("answer").1.clone();
        std::thread::sleep(Duration::from_millis(300));
        seen.extend(frames.try_iter());
        let last = seen
            .iter()
            .filter(|(_, frame)| frame["event"] == "sound")
            .map(|(at, _)| *at)
            .max()
            .expect("sound");
        let delay = last.saturating_duration_since(revoked) + Duration::from_millis(10);
        println!(
            "last sound {delay:?} after the revocation, {}",
            answer["result"]
        );
        assert!(delay < Duration::from_millis(80));
    }
    println!("speaking took {:.1} s", begun.elapsed().as_secs_f32());
    send(json!({"id": 3, "method": "listen", "params": {
        "domain": "home", "activity": "silero-vad-6.3-16k",
        "recognizer": "moonshine-tiny-en", "echo": "system",
    }}));
    until(&|frame| frame["id"] == 3);
    let speech = folder("LATTICE_SPEECH_SAMPLES").join("beckett.wav");
    let speech = read_wav(&std::fs::read(speech).expect("file")).expect("wav");
    let mut speech = resample(&speech.samples, speech.rate, 16_000);
    speech.resize(speech.len() + 16_000, 0.0);
    for (index, chunk) in speech.chunks(320).enumerate() {
        let bytes: Vec<u8> = chunk
            .iter()
            .flat_map(|sample| ((sample * 32_767.0) as i16).to_le_bytes())
            .collect();
        let pcm = base64::engine::general_purpose::STANDARD.encode(bytes);
        send(json!({"method": "sound", "params": {"pcm": pcm}}));
        if index % 5 == 4 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    send(json!({"id": 4, "method": "deafen"}));
    let seen = until(&|frame| frame["id"] == 4);
    let text: Vec<&str> = seen
        .iter()
        .filter(|(_, frame)| frame["event"] == "segment")
        .filter_map(|(_, frame)| frame["text"].as_str())
        .collect();
    let text = text.join(" ").to_lowercase();
    println!("heard: {text}");
    for word in ["ever", "tried", "failed", "again", "better"] {
        assert!(text.contains(word), "{word}");
    }
    drop(input);
    assert!(process.wait().expect("end").success());
}
