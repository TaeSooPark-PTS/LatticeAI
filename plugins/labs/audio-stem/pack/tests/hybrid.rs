//! A tiny network of the HTDemucs shape with drawn weights, against a second program that works the
//! same way and gives the parts of a public model.

use std::collections::BTreeMap;
use std::error::Error;
use std::f64::consts::TAU;

use audio_stem_pack::torch::Saved;
use audio_stem_pack::AudioStem;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, OutputFile};
use serde::Deserialize;
use serde_json::{json, Map};
use small_model::files::Source;
use small_model::math::Dice;

type Test = Result<(), Box<dyn Error>>;

const RATE: usize = 44_100;

#[derive(Deserialize)]
struct Expected {
    every: usize,
    shapes: Vec<(String, Vec<usize>)>,
    parts: BTreeMap<String, Vec<Vec<f32>>>,
}

fn expected() -> Result<Expected, serde_json::Error> {
    serde_json::from_str(include_str!("files/hybrid.json"))
}

/// The weights as a safetensors file.
fn model(shapes: &[(String, Vec<usize>)]) -> Result<Vec<u8>, serde_json::Error> {
    let mut dice = Dice(5);
    let (mut head, mut data) = (Map::new(), Vec::new());
    for (name, shape) in shapes {
        let start = data.len();
        for _ in 0..shape.iter().product() {
            data.extend(((dice.part() - 0.5) * 0.5).to_le_bytes());
        }
        let place = json!({"dtype": "F32", "shape": shape, "data_offsets": [start, data.len()]});
        head.insert(name.clone(), place);
    }
    let head = serde_json::to_vec(&head)?;
    Ok([&(head.len() as u64).to_le_bytes()[..], &head, &data].concat())
}

fn song() -> Vec<[f32; 2]> {
    let near = |value: f64| ((value * 32_768.0).round_ties_even() / 32_768.0) as f32;
    let at = |at: usize| {
        let wave = |tone: f64| (TAU * tone * at as f64 / RATE as f64).sin();
        let slow = (TAU * 2.0 * at as f64 / RATE as f64).cos();
        [
            near(0.3 * wave(220.0) + 0.2 * wave(3.0) * wave(660.0)),
            near(0.25 * wave(331.0) * slow),
        ]
    };
    (0..9 * RATE).map(at).collect()
}

fn bytes(file: OutputFile) -> Result<Vec<u8>, Box<dyn Error>> {
    Ok(match file.content {
        Content::Inline(bytes) => bytes.0,
        Content::File(path) => {
            let bytes = std::fs::read(&path)?;
            std::fs::remove_file(path)?;
            bytes
        }
    })
}

fn host(model: &[u8]) -> Result<MemoryHost, Box<dyn Error>> {
    let mut file = WavWriter::create(2, RATE as u32, SampleFormat::Float32)?;
    file.write(song().as_flattened())?;
    let song = bytes(file.finish("song.wav")?)?;
    Ok(MemoryHost::for_pack::<AudioStem>()?
        .file("song", "song.wav", "audio/wav", &song)
        .file("model", "955717e8.th", "application/octet-stream", model))
}

/// Nine seconds need two pieces that fade into each other.
#[test]
fn one_file_gives_all_parts() -> Test {
    let expected = expected()?;
    let host = host(&model(&expected.shapes)?)?;
    let done = host.run::<AudioStem>("separate", json!({"format": "float32"}))?;
    let names: Vec<_> = done.files.iter().map(|file| file.name.clone()).collect();
    assert_eq!(names, ["drums.wav", "bass.wav", "other.wav", "vocals.wav"]);
    assert_eq!(done.output["duration_ms"], 9_000);
    for file in done.files {
        let wanted = &expected.parts[file.name.trim_end_matches(".wav")];
        let all = bytes(file)?;
        let samples = all[44..].as_chunks::<4>().0.iter();
        let samples: Vec<f32> = samples.map(|part| f32::from_le_bytes(*part)).collect();
        assert_eq!(samples.len(), 2 * 9 * RATE);
        for (channel, wanted) in wanted.iter().enumerate() {
            for (at, wanted) in wanted.iter().enumerate() {
                let found = samples[at * expected.every * 2 + channel];
                assert!((found - wanted).abs() < 1e-4, "{found} {wanted} {at}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_model_of_another_size_is_told() -> Test {
    let mut shapes = expected()?.shapes;
    let changed = shapes
        .iter_mut()
        .find(|(name, _)| name == "tdecoder.3.conv_tr.bias");
    let (_, shape) = changed.ok_or("the name is missing")?;
    *shape = vec![12];
    let refused = host(&model(&shapes)?)?.run::<AudioStem>("separate", json!({}));
    let error = refused.err().ok_or("it was accepted")?;
    assert!(error.message.contains("four parts"), "{}", error.message);
    Ok(())
}

#[test]
fn half_precision_beside_a_note_is_read() -> Test {
    let file = Saved::read(include_bytes!("files/half.pth"))?;
    let weight = file.get("weight", &[2, 3])?;
    assert_eq!(weight, [1.5, -2.0, 0.25, 3.0, 4.0, 5.0]);
    assert_eq!(file.get("fine", &[2])?, [0.5, 7.0]);
    assert_eq!(file.count(), 8);
    Ok(())
}
