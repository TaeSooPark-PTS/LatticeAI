//! Conversations of made-up voices, and a stand-in for the speaker model.

use audio_diarization_pack::prints::all;
use audio_diarization_pack::score::{read, score, write, Turn};
use audio_diarization_pack::{AudioDiarization, LISTENER};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Bytes, Content, ErrorCode, InferenceRequest, PackError, PackResult, Tensor, TensorElement,
};
use serde_json::{json, Value};

const RATE: usize = 16_000;

/// Tones that belong to one voice.
const VOICES: [[f32; 3]; 3] = [
    [210.0, 900.0, 2_300.0],
    [330.0, 1_400.0, 3_100.0],
    [520.0, 1_900.0, 4_200.0],
];

/// A conversation with short pauses, and who really speaks when.
fn conversation(order: &[(usize, u64)]) -> (Vec<u8>, Vec<Turn>) {
    let mut state = 77_u32;
    let mut noise = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 16) as f32 / 65_536.0 - 0.5
    };
    let mut samples: Vec<f32> = (0..RATE / 2).map(|_| 0.002 * noise()).collect();
    let mut turns = Vec::new();
    for (voice, ms) in order {
        let start_ms = (samples.len() * 1_000 / RATE) as u64;
        for at in 0..*ms as usize * RATE / 1_000 {
            let time = at as f32 / RATE as f32;
            let rhythm = 0.55 + 0.45 * (std::f32::consts::TAU * 4.0 * time).sin();
            let tones = VOICES[*voice]
                .iter()
                .map(|tone| (std::f32::consts::TAU * tone * time).sin());
            samples.push(0.08 * rhythm * tones.sum::<f32>() + 0.004 * noise());
        }
        turns.push(Turn {
            start_ms,
            end_ms: start_ms + ms,
            speaker: format!("참석자{voice}"),
        });
        samples.extend((0..RATE / 2).map(|_| 0.002 * noise()));
    }
    let mut wav = b"RIFF".to_vec();
    wav.extend((samples.len() as u32 * 2 + 36).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend((RATE as u32).to_le_bytes());
    wav.extend((RATE as u32 * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((samples.len() as u32 * 2).to_le_bytes());
    wav.extend(
        samples
            .iter()
            .flat_map(|sample| ((sample * 32_767.0) as i16).to_le_bytes()),
    );
    (wav, turns)
}

fn floats(data: &Content) -> Vec<f32> {
    match data {
        Content::Inline(Bytes(bytes)) => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect(),
        Content::File(_) => Vec::new(),
    }
}

/// Answers with the bands above 700 Hz that move twice the mean. Everything else is alike in all
/// of these voices, which a real model has learned to ignore.
fn stand_in(request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
    if request.model == LISTENER {
        let text = "this model is not installed";
        return Err(PackError::new(ErrorCode::Unavailable, text));
    }
    let input = &request.inputs[0];
    assert_eq!(
        (input.name.as_str(), input.shape[0], input.shape[2]),
        ("feats", 1, 80)
    );
    let values = floats(&input.data);
    assert_eq!(values.len() as u64, input.shape[1] * 80);
    let mut moves: Vec<f32> = (0..80)
        .map(|bin| {
            values
                .iter()
                .skip(bin)
                .step_by(80)
                .map(|value| value * value)
                .sum::<f32>()
                .sqrt()
        })
        .collect();
    moves[..20].fill(0.0);
    let mean = moves.iter().sum::<f32>() / 80.0;
    let bytes = moves
        .iter()
        .flat_map(|value| (value - 2.0 * mean).max(0.0).to_le_bytes())
        .collect();
    Ok(vec![Tensor {
        name: "embs".into(),
        element: TensorElement::F32,
        shape: vec![1, 80],
        data: Content::Inline(Bytes(bytes)),
    }])
}

fn host(wav: &[u8]) -> PackResult<MemoryHost> {
    let host = MemoryHost::for_pack::<AudioDiarization>()?;
    Ok(host
        .file("recording", "주간 회의.wav", "audio/wav", wav)
        .inference(stand_in))
}

fn refused<T>(result: PackResult<T>) -> PackError {
    match result {
        Ok(_) => PackError::internal("it was accepted"),
        Err(error) => error,
    }
}

const MEETING: [(usize, u64); 8] = [
    (0, 6_000),
    (1, 4_500),
    (0, 2_500),
    (2, 7_000),
    (1, 3_000),
    (2, 1_500),
    (0, 5_000),
    (1, 6_500),
];

#[test]
fn turns_are_found() -> PackResult<()> {
    let (wav, truth) = conversation(&MEETING);
    for input in [json!({}), json!({"speakers": 3})] {
        let outcome = host(&wav)?.run::<AudioDiarization>("diarize", input)?;
        assert_eq!(outcome.output["speakers"].as_array().map(Vec::len), Some(3));
        let Content::Inline(Bytes(file)) = &outcome.files[0].content else {
            return Err(PackError::internal("the file is missing"));
        };
        let found = read(&String::from_utf8_lossy(file), "/found")?;
        let result = score(&truth, &found, 0)?;
        eprintln!("diarization error rate {:.4}", result.error_rate);
        assert!(result.error_rate < 0.05, "{result:?}");
        assert!(!outcome.output.to_string().contains("vector"));
    }
    Ok(())
}

/// No action leaves a voiceprint behind unless the person agreed and the owner approved it.
#[test]
fn no_voiceprint_is_kept_without_consent() -> PackResult<()> {
    let (wav, _) = conversation(&MEETING);
    let input = |consented: bool| json!({"name": "김하나", "start_ms": 600, "end_ms": 6_000, "consented": consented});
    let plain = host(&wav)?;
    plain.run::<AudioDiarization>("diarize", json!({"recognize": true}))?;
    let error = refused(plain.run::<AudioDiarization>("remember", input(false)));
    assert_eq!(error.code, ErrorCode::Denied);
    assert!(plain.authorized().is_empty() && all(&plain)?.is_empty());
    let refusing = host(&wav)?.refusing();
    assert_eq!(
        refused(refusing.run::<AudioDiarization>("remember", input(true))).code,
        ErrorCode::Denied
    );
    assert!(all(&refusing)?.is_empty());
    let short = host(&wav)?;
    let part = json!({"name": "김하나", "start_ms": 600, "end_ms": 1_600, "consented": true});
    assert_eq!(
        refused(short.run::<AudioDiarization>("remember", part)).code,
        ErrorCode::InvalidInput
    );
    assert!(all(&short)?.is_empty());
    Ok(())
}

#[test]
fn remembered_voices_are_recognized_and_forgotten() -> PackResult<()> {
    let (wav, _) = conversation(&MEETING);
    let host = host(&wav)?;
    let part = json!({"name": "김하나", "start_ms": 600, "end_ms": 6_000, "consented": true});
    host.run::<AudioDiarization>("remember", part)?;
    assert_eq!(host.authorized()[0].kind, "voiceprint.store");
    assert_eq!(host.authorized()[0].payload["name"], "김하나");
    let names = |output: &Value| -> Vec<Value> {
        output["speakers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|speaker| speaker["name"].clone())
            .collect()
    };
    let output = host
        .run::<AudioDiarization>("diarize", json!({"recognize": true}))?
        .output;
    assert_eq!(names(&output), [json!("김하나"), Value::Null, Value::Null]);
    let output = host.run::<AudioDiarization>("diarize", json!({}))?.output;
    assert_eq!(names(&output), [Value::Null, Value::Null, Value::Null]);
    let output = MemoryHost::for_pack::<AudioDiarization>()?
        .run::<AudioDiarization>("voices", json!({}))?
        .output;
    assert_eq!(output, json!({"voices": []}));
    assert!(audio_diarization_pack::prints::forget(&host, "김하나")?);
    assert!(all(&host)?.is_empty());
    Ok(())
}

#[test]
fn a_missing_or_odd_model_is_told() -> PackResult<()> {
    let (wav, turns) = conversation(&[(0, 3_000)]);
    let without =
        MemoryHost::for_pack::<AudioDiarization>()?.file("recording", "a.wav", "audio/wav", &wav);
    assert_eq!(
        refused(without.run::<AudioDiarization>("diarize", json!({}))).code,
        ErrorCode::Unavailable
    );
    for shape in [vec![1, 81], vec![], vec![u64::MAX, 2]] {
        let odd = MemoryHost::for_pack::<AudioDiarization>()?
            .file("recording", "a.wav", "audio/wav", &wav)
            .inference(move |request| {
                let mut answer = stand_in(request)?;
                answer[0].shape = shape.clone();
                Ok(answer)
            });
        assert_eq!(
            refused(odd.run::<AudioDiarization>("diarize", json!({}))).code,
            ErrorCode::Internal
        );
    }
    assert!(write("a b", &turns).starts_with("SPEAKER a_b 1 0.500 3.000"));
    Ok(())
}

/// Hears speech in every window up to the tenth second and nothing after it, however loud it is.
fn listener(request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
    if request.model != LISTENER {
        return stand_in(request);
    }
    let input = &request.inputs[0];
    assert_eq!((input.name.as_str(), input.shape[1]), ("sound", 512));
    let count = floats(&input.data).len() as u64 / 512;
    assert_eq!(input.shape[0], count);
    let chance = |window: u64| if window * 512 < 160_000 { 0.9_f32 } else { 0.1 };
    let bytes = (0..count).flat_map(|window| chance(window).to_le_bytes());
    Ok(vec![Tensor {
        name: "speech".into(),
        element: TensorElement::F32,
        shape: vec![count],
        data: Content::Inline(Bytes(bytes.collect())),
    }])
}

#[test]
fn a_model_that_hears_speech_decides_over_loudness() -> PackResult<()> {
    let (wav, _) = conversation(&MEETING);
    let host = MemoryHost::for_pack::<AudioDiarization>()?
        .file("recording", "meeting.wav", "audio/wav", &wav)
        .inference(listener);
    let outcome = host.run::<AudioDiarization>("diarize", json!({}))?;
    let turns = outcome.output["turns"].as_array();
    let ends = turns.into_iter().flatten();
    let end = ends.filter_map(|turn| turn["end_ms"].as_u64()).max();
    let end = end.ok_or_else(|| PackError::internal("nobody spoke"))?;
    assert!((9_900..=10_100).contains(&end), "{end}");
    Ok(())
}
