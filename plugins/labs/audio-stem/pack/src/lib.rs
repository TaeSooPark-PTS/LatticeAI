//! Takes a song apart into voice, drums, bass and the rest, with a model that the user brings. The
//! song itself never changes. Every part is a new file.

pub mod net;
pub mod score;
pub mod share;
pub mod torch;
pub mod waves;

use std::sync::atomic::Ordering;
use std::time::Duration;

use audio_text_edit::pcm::Pcm;
use audio_text_edit::resample::to_rate;
use audio_text_edit::source::decode;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use audio_text_edit::work::checkpoint;
use lattice_pack_sdk::{
    input, read_all, Blob, ErrorCode, Host, Outcome, OutputFile, Pack, PackError, PackResult,
    Request,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::net::{loud, Net, Work};
use crate::waves::{Ear, Voice, CHANNELS, RATE};

const MAX_SECONDS: f64 = 900.0;
/// All parts together, in bytes.
const MAX_RESULT: usize = 1_000 << 20;
const MAX_MODEL: u64 = 1 << 30;
/// Pieces of the song whose shares are found together. The public models were judged with as many.
const TOGETHER: usize = 300;
/// Memory that networks may use for what they know of the song, in numbers.
const ROOM: usize = 1 << 30;

/// The pack.
#[derive(Debug, Default)]
pub struct AudioStem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Part {
    Vocals,
    Drums,
    Bass,
    Other,
    Rest,
}

impl Part {
    /// The part that a file is for, by its name.
    fn of(blob: &Blob) -> PackResult<Self> {
        let name = blob.name.to_lowercase();
        let known = [
            ("vocal", Self::Vocals),
            ("drum", Self::Drums),
            ("bass", Self::Bass),
            ("other", Self::Other),
            ("rest", Self::Rest),
        ];
        let part = known.iter().find(|(word, _)| name.contains(word));
        part.map(|(_, part)| *part).ok_or_else(|| {
            let text = format!(
                "`{}` does not say its part: vocals, drums, bass or other",
                blob.name
            );
            PackError::invalid(text).at(format!("/inputs/{}", blob.slot))
        })
    }

    fn file(self) -> &'static str {
        match self {
            Self::Vocals => "vocals.wav",
            Self::Drums => "drums.wav",
            Self::Bass => "bass.wav",
            Self::Other => "other.wav",
            Self::Rest => "rest.wav",
        }
    }
}

#[derive(Deserialize)]
struct SeparateInput {
    #[serde(default = "yes")]
    refine: bool,
    #[serde(default)]
    format: SampleFormat,
}

fn yes() -> bool {
    true
}

/// Files of a slot with their parts, in the usual order.
fn by_part<'a>(request: &'a Request, slot: &str) -> PackResult<Vec<(Part, &'a Blob)>> {
    let own = request.blobs.iter().filter(|blob| blob.slot == slot);
    let mut parts: Vec<(Part, &Blob)> = own
        .map(|blob| Ok((Part::of(blob)?, blob)))
        .collect::<PackResult<_>>()?;
    parts.sort_by_key(|(part, _)| *part);
    if parts.is_empty() {
        return Err(PackError::invalid("a file is required").at(format!("/inputs/{slot}")));
    }
    if let Some(two) = parts.windows(2).find(|two| two[0].0 == two[1].0) {
        let text = format!(
            "`{}` and `{}` are for the same part",
            two[0].1.name, two[1].1.name
        );
        return Err(PackError::invalid(text).at(format!("/inputs/{slot}")));
    }
    Ok(parts)
}

fn sound(host: &dyn Host, blob: &Blob) -> PackResult<Pcm> {
    let sound = decode(host, blob)?;
    if sound.seconds() > MAX_SECONDS {
        let text = "a song may last 15 minutes";
        return Err(PackError::new(ErrorCode::LimitExceeded, text));
    }
    let sound = to_rate(host, sound, RATE)?;
    if sound.frames == 0 {
        return Err(PackError::invalid("the song is empty").at(format!("/inputs/{}", blob.slot)));
    }
    Ok(sound)
}

/// What each network needs to know of the song to tell how loud its part is.
fn listen(host: &dyn Host, nets: &[Net], ear: &mut Ear) -> PackResult<Vec<Vec<f32>>> {
    let count = waves::pieces(ear.samples());
    let mut songs: Vec<Vec<f32>> = nets.iter().map(|_| Vec::new()).collect();
    for first in (0..count).step_by(TOGETHER) {
        checkpoint(host)?;
        host.progress((first * 100 / count) as u32, "listening");
        let loud = loud(&ear.pieces(first, TOGETHER.min(count - first))?);
        std::thread::scope(|scope| {
            for (net, song) in nets.iter().zip(&mut songs) {
                let loud = &loud;
                scope.spawn(move || song.extend(net.take_in(loud)));
            }
        });
    }
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let largest = nets.iter().map(Net::hidden).max().unwrap_or(1);
    let at_once = (threads / 2)
        .min(ROOM / (count * largest * 6).max(1))
        .max(1);
    let work = Work::default();
    let steps = nets.iter().map(Net::steps).sum::<usize>() * count;
    let mut heard = Vec::new();
    for (nets, songs) in nets.chunks(at_once).zip(songs.chunks(at_once)) {
        let done: PackResult<Vec<Vec<f32>>> = std::thread::scope(|scope| {
            let threads: Vec<_> = nets
                .iter()
                .zip(songs)
                .map(|(net, song)| scope.spawn(|| net.listen(song, &work)))
                .collect();
            while !threads.iter().all(|thread| thread.is_finished()) {
                std::thread::sleep(Duration::from_millis(50));
                let done = work.done.load(Ordering::Relaxed);
                host.progress(100 + (done * 700 / steps) as u32, "listening");
                if host.cancelled() {
                    work.stop.store(true, Ordering::Relaxed);
                }
            }
            let done = threads.into_iter().map(|thread| {
                let broken = |_| PackError::internal("a network stopped working");
                thread.join().map_err(broken)
            });
            done.collect()
        });
        checkpoint(host)?;
        heard.extend(done?);
    }
    Ok(heard)
}

fn separate(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: SeparateInput = input(request)?;
    let models = by_part(request, "model")?;
    let song = request
        .blob("song")
        .ok_or_else(|| PackError::invalid("a song is required").at("/inputs/song"))?;
    let mut parts: Vec<Part> = models.iter().map(|(part, _)| *part).collect();
    if parts.contains(&Part::Rest) {
        return Err(PackError::invalid("no model is for the rest").at("/inputs/model"));
    }
    let nets: Vec<Net> = models
        .iter()
        .map(|(_, blob)| Net::open(&read_all(host, blob, MAX_MODEL)?))
        .collect::<PackResult<_>>()?;
    let rest = parts.len() < 4;
    if rest {
        parts.push(Part::Rest);
    }
    let mut ear = Ear::new(sound(host, song)?);
    let samples = ear.samples() as usize;
    let bytes = match input.format {
        SampleFormat::Pcm16 => 2,
        SampleFormat::Pcm24 => 3,
        SampleFormat::Float32 => 4,
    };
    if samples * CHANNELS * bytes * parts.len() > MAX_RESULT {
        let text = "the parts of this song are too large in this format";
        return Err(PackError::new(ErrorCode::LimitExceeded, text).at("/format"));
    }
    let count = waves::pieces(ear.samples());
    let heard = listen(host, &nets, &mut ear)?;
    let mut voices: Vec<Voice> = parts.iter().map(|_| Voice::new()).collect();
    let mut files: Vec<WavWriter> = parts
        .iter()
        .map(|_| WavWriter::create(CHANNELS, RATE, input.format))
        .collect::<PackResult<_>>()?;
    let mut power = vec![0.0; parts.len()];
    let mut written = 0;
    for first in (0..count).step_by(TOGETHER) {
        checkpoint(host)?;
        host.progress(800 + (first * 200 / count) as u32, "sharing");
        let own = first..(first + TOGETHER).min(count);
        let song = ear.pieces(first, own.len())?;
        let loud = loud(&song);
        let loud: Vec<Vec<f32>> = std::thread::scope(|scope| {
            let threads: Vec<_> = nets
                .iter()
                .zip(&heard)
                .map(|(net, heard)| {
                    let heard = &heard[own.start * net.hidden()..own.end * net.hidden()];
                    let loud = &loud;
                    scope.spawn(move || net.loudness(heard, loud))
                })
                .collect();
            let done = threads.into_iter().map(|thread| match thread.join() {
                Ok(loud) => loud,
                Err(broken) => std::panic::resume_unwind(broken),
            });
            done.collect()
        });
        let shares = share::share(&song, &loud, rest, input.refine);
        let last = own.end == count;
        let mut length = 0;
        for (at, share) in shares.iter().enumerate() {
            let mut sound = voices[at].say(share, last);
            sound.truncate((samples - written) * CHANNELS);
            power[at] += sound
                .iter()
                .map(|value| f64::from(*value).powi(2))
                .sum::<f64>();
            files[at].write(&sound)?;
            length = sound.len() / CHANNELS;
        }
        written += length;
    }
    let levels = parts.iter().zip(&power).map(|(part, power)| {
        let mean = power / (samples * CHANNELS) as f64;
        json!({"part": part, "level_db": rounded(10.0 * (mean + 1e-12).log10())})
    });
    let mut outcome = Outcome::json(json!({
        "parts": levels.collect::<Vec<_>>(),
        "duration_ms": samples as u64 * 1_000 / u64::from(RATE),
        "weights": nets.iter().map(Net::weights).sum::<usize>(),
    }));
    outcome.files = parts
        .iter()
        .zip(files)
        .map(|(part, file)| file.finish(part.file()))
        .collect::<PackResult<Vec<OutputFile>>>()?;
    Ok(outcome)
}

fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Stereo samples, and the same twice for a sound with one channel.
fn stereo(host: &dyn Host, blob: &Blob) -> PackResult<Vec<f32>> {
    let mut sound = sound(host, blob)?;
    let (width, samples) = (sound.channels, sound.to_vec()?);
    let frames = samples.chunks_exact(width);
    Ok(frames
        .flat_map(|frame| [frame[0], frame[1.min(width - 1)]])
        .collect())
}

fn measure(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let (truth, found) = (by_part(request, "truth")?, by_part(request, "found")?);
    let same = truth.len() == found.len();
    if !same || truth.iter().zip(&found).any(|(a, b)| a.0 != b.0) {
        let text = "each true part needs its separated one, and the other way round";
        return Err(PackError::invalid(text).at("/inputs/found"));
    }
    let read = |parts: &[(Part, &Blob)]| {
        parts
            .iter()
            .map(|(_, blob)| {
                checkpoint(host)?;
                stereo(host, blob)
            })
            .collect::<PackResult<Vec<_>>>()
    };
    let (sounds, separated) = (read(&truth)?, read(&found)?);
    let second = RATE as usize * CHANNELS;
    let after = score::seconds(&sounds, &separated, second);
    let before = request
        .blob("song")
        .map(|song| {
            let song = stereo(host, song)?;
            let same = vec![song; sounds.len()];
            PackResult::Ok(score::seconds(&sounds, &same, second))
        })
        .transpose()?;
    let whole = after.first().map_or(0, Vec::len);
    if whole == 0 {
        let text = "there is no second in which every part can be heard";
        return Err(PackError::invalid(text).at("/inputs/truth"));
    }
    let middle = |list: &[f64]| score::middle(list).map(rounded);
    let parts: Vec<_> = truth
        .iter()
        .enumerate()
        .map(|(at, (part, _))| {
            json!({
                "part": part,
                "sdr_db": middle(&after[at]),
                "song_sdr_db": before.as_ref().and_then(|before| middle(&before[at])),
            })
        })
        .collect();
    let all = after.iter().filter_map(|list| score::middle(list));
    Ok(Outcome::json(json!({
        "parts": parts,
        "mean_sdr_db": rounded(all.sum::<f64>() / after.len() as f64),
        "seconds": whole,
    })))
}

impl Pack for AudioStem {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "separate" => separate(host, request),
            "measure" => measure(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
