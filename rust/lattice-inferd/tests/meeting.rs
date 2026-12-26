//! Holds a meeting with the real voice as its people and the real recognizer as its scribe.
//! `LATTICE_SPEECH_MODELS` names a folder that holds `supertonic-3-int8/`,
//! `moonshine-tiny-en/` and `silero-vad-6.3-16k/`, each with its manifest.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use lattice_inferd::audio::resample;
use lattice_inferd::daemon::{InstalledEngines, SpeechEngines};
use lattice_inferd::meeting::{notes, Meeting, Owner, Recorder, Source, Written};

const RECOGNIZER: &str = "moonshine-tiny-en";

fn engines() -> InstalledEngines {
    let folder = std::env::var("LATTICE_SPEECH_MODELS").expect("LATTICE_SPEECH_MODELS is not set");
    InstalledEngines::new(PathBuf::from(folder))
}

fn recorder(engines: &InstalledEngines, known: HashMap<String, String>) -> Recorder {
    let mut detectors = engines
        .detectors("silero-vad-6.3-16k", 2)
        .expect("detectors");
    let detectors = [
        detectors.pop().expect("detector"),
        detectors.pop().expect("detector"),
    ];
    let recognizer = engines.recognizer(RECOGNIZER, None).expect("recognizer");
    Recorder::new(RECOGNIZER, recognizer, detectors, known)
}

#[test]
#[ignore = "needs the speech models; run with --nocapture"]
fn a_spoken_meeting_becomes_notes() {
    use Source::{Microphone, System};
    let script = [
        (
            System,
            "Good morning everyone. The release went well last week.",
        ),
        (Microphone, "I will send the test report by tomorrow."),
        (
            System,
            "Thank you. Sales went up by ten percent in November.",
        ),
        (System, "Please review the contract before Monday."),
        (
            Microphone,
            "That sounds good. We need to update the website.",
        ),
        (System, "Alright. See you next week."),
    ];
    let engines = engines();
    let mut lanes = [Vec::new(), Vec::new()];
    let mut spoken = Vec::new();
    for (source, line) in script {
        let voice = usize::from(source == System);
        let mut synthesizer = engines
            .synthesizer("supertonic-3-int8", voice)
            .expect("voice");
        let sound = synthesizer
            .synthesize(line, "en", &|| false)
            .expect("speech")
            .expect("not cancelled");
        let sound: Vec<i16> = resample(&sound, synthesizer.rate(), 16_000)
            .iter()
            .map(|sample| (sample * 32_767.0) as i16)
            .collect();
        let start = lanes[voice].len();
        let end = start + sound.len();
        spoken.push((line, start as u64 / 16, end as u64 / 16));
        lanes[voice].extend(sound);
        lanes[voice].resize(end + 16_000, 0);
        lanes[1 - voice].resize(end + 16_000, 0);
    }
    let hold = |known| {
        let mut recorder = recorder(&engines, known);
        let begun = Instant::now();
        for (microphone, system) in lanes[0].chunks(1_600).zip(lanes[1].chunks(1_600)) {
            recorder.hear(Microphone, None, microphone).expect("heard");
            recorder.hear(System, None, system).expect("heard");
        }
        recorder.finish().expect("finished");
        println!(
            "{:.1} s of meeting written down in {:.2} s, {:?}",
            lanes[0].len() as f32 / 16_000.0,
            begun.elapsed().as_secs_f32(),
            recorder.written()
        );
        recorder
    };
    let first = hold(HashMap::new());
    let segments = first.segments();
    for segment in &segments {
        println!("{segment:?}");
    }
    let meeting = Meeting {
        id: "m".into(),
        title: "Release".into(),
        started_at: "2026-12-24T10:00:00+09:00".into(),
        ..Meeting::default()
    };
    let minutes = notes(meeting.clone(), &segments);
    for action in &minutes.actions {
        println!("{action:?}");
    }
    let expected = [
        (1, Owner::Speaker, Some("2026-12-25")),
        (3, Owner::Listener, Some("2026-12-28")),
        (4, Owner::Group, None),
    ];
    assert_eq!(minutes.actions.len(), expected.len());
    for (action, (line, owner, on)) in minutes.actions.iter().zip(expected) {
        assert_eq!(action.owner, owner);
        let due = action.due.as_ref().and_then(|due| due.on.as_deref());
        assert_eq!(due, on);
        let (_, start, end) = spoken[line];
        let evidence = &action.evidence[0];
        assert!(evidence.start_ms.abs_diff(start) < 1_000 || evidence.start_ms < start);
        assert!(evidence.end_ms > start && evidence.start_ms < end);
    }
    let known = segments
        .iter()
        .map(|segment| (segment.key.clone(), segment.text.clone()))
        .collect();
    let again = hold(known);
    let expected = Written {
        recognized: 0,
        reused: segments.len() as u64,
        failed: 0,
    };
    assert_eq!(again.written(), expected);
    assert_eq!(notes(meeting, &again.segments()), minutes);
}
