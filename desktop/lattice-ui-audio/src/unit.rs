//! The voice unit of macOS. It plays and listens at once, so it can take its own sound out of
//! what it hears.

use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::render_callback::{data, Args};
use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
use coreaudio::Error;
use lattice_ui_core::voice::{Cancellation, Input, RATE};
use tokio::sync::mpsc::Sender;

use crate::pcm::Ear;
use crate::{with, Opened, Shared};

const SPEAKER_RATE: u32 = 48_000;
/// `kAudioOutputUnitProperty_IsRunning`
const IS_RUNNING: u32 = 2001;
/// `kAUVoiceIOProperty_BypassVoiceProcessing`
const BYPASS: u32 = 2100;

type Plain = Args<data::NonInterleaved<f32>>;

fn format(rate: u32) -> StreamFormat {
    StreamFormat {
        sample_rate: f64::from(rate),
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT
            | LinearPcmFlags::IS_PACKED
            | LinearPcmFlags::IS_NON_INTERLEAVED,
        channels: 1,
    }
}

pub fn open(pieces: &Sender<Input>, queue: &Shared) -> Result<Opened, Error> {
    let mut ear = Ear::new(RATE, pieces.clone()).map_err(|_| Error::Unspecified)?;
    let queue = Shared::clone(queue);
    let mut unit = AudioUnit::new_uninitialized(IOType::VoiceProcessingIO)?;
    unit.set_stream_format(format(RATE), Scope::Output, Element::Input)?;
    unit.set_stream_format(format(SPEAKER_RATE), Scope::Input, Element::Output)?;
    unit.set_input_callback(move |mut heard: Plain| {
        if let Some(samples) = heard.data.channels_mut().next() {
            ear.hear(samples.iter().copied());
        }
        Ok(())
    })?;
    unit.set_render_callback(move |mut asked: Plain| {
        with(&queue, |queue| {
            if let Some(samples) = asked.data.channels_mut().next() {
                samples.fill_with(|| queue.next());
            }
        });
        Ok(())
    })?;
    unit.initialize()?;
    unit.start()?;
    let cancellation = cancellation(&unit);
    Ok(Opened {
        cancellation,
        rate: Some(SPEAKER_RATE),
        _running: Box::new(unit),
    })
}

/// Asks the running unit itself whether it removes the echo.
fn cancellation(unit: &AudioUnit) -> Cancellation {
    let says = |property| unit.get_property::<u32>(property, Scope::Global, Element::Output);
    match (says(IS_RUNNING), says(BYPASS)) {
        (Ok(1..), Ok(0)) => Cancellation::Confirmed,
        _ => Cancellation::Requested,
    }
}
