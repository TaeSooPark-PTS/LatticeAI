//! The default devices of the system, as `cpal` opens them.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use lattice_ui_core::voice::{Cancellation, Input, NoSound};
use tokio::sync::mpsc::Sender;

use crate::pcm::{Ear, Queue};
use crate::{with, Opened, Shared};

fn failure(error: cpal::Error) -> NoSound {
    match error.kind() {
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => NoSound::Missing,
        ErrorKind::PermissionDenied => NoSound::Forbidden,
        _ => NoSound::Failed(error.to_string()),
    }
}

/// Tells that the device is gone. What the system repairs by itself is not worth a word.
fn lost(pieces: Sender<Input>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |error| match error.kind() {
        ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
        _ => {
            let pieces = pieces.clone();
            // WHY: the queue may be full, and the thread of the device must not wait for it.
            std::thread::spawn(move || pieces.blocking_send(Input::Lost));
        }
    }
}

/// Calls a function for the sample type that a device uses.
macro_rules! typed {
    ($format:expr, $call:ident($($argument:expr),*)) => {
        match $format {
            SampleFormat::I8 => $call::<i8>($($argument),*),
            SampleFormat::I16 => $call::<i16>($($argument),*),
            SampleFormat::I32 => $call::<i32>($($argument),*),
            SampleFormat::U8 => $call::<u8>($($argument),*),
            SampleFormat::U16 => $call::<u16>($($argument),*),
            SampleFormat::U32 => $call::<u32>($($argument),*),
            SampleFormat::F32 => $call::<f32>($($argument),*),
            SampleFormat::F64 => $call::<f64>($($argument),*),
            other => Err(NoSound::Failed(format!("samples of the type {other}"))),
        }
    };
}

fn listen<T>(
    device: &Device,
    config: StreamConfig,
    pieces: &Sender<Input>,
) -> Result<Stream, NoSound>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let mut ear = Ear::new(config.sample_rate, pieces.clone())?;
    let hear = move |samples: &[T], _: &_| {
        let mixed = samples.chunks_exact(channels).map(|frame| {
            let sum: f32 = frame.iter().map(|sample| f32::from_sample_(*sample)).sum();
            sum / channels as f32
        });
        ear.hear(mixed);
    };
    let stream = device.build_input_stream(config, hear, lost(pieces.clone()), None);
    stream.map_err(failure)
}

fn speak<T>(device: &Device, config: StreamConfig, queue: &Shared) -> Result<Stream, NoSound>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels.max(1));
    let queue = Shared::clone(queue);
    let play = move |samples: &mut [T], _: &_| {
        with(&queue, |queue: &mut Queue| {
            for frame in samples.chunks_mut(channels) {
                frame.fill(T::from_sample_(queue.next()));
            }
        });
    };
    // WHY: without a speaker the conversation goes on in writing.
    let stream = device.build_output_stream(config, play, |_| {}, None);
    stream.map_err(failure)
}

fn speaker(queue: &Shared) -> Result<(Stream, u32), NoSound> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or(NoSound::Missing)?;
    let config = device.default_output_config().map_err(failure)?;
    let format = config.sample_format();
    let config = StreamConfig::from(config);
    let stream = typed!(format, speak(&device, config, queue))?;
    stream.play().map_err(failure)?;
    Ok((stream, config.sample_rate))
}

pub fn open(pieces: &Sender<Input>, queue: &Shared) -> Result<Opened, NoSound> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or(NoSound::Missing)?;
    let config = device.default_input_config().map_err(failure)?;
    let format = config.sample_format();
    let config = StreamConfig::from(config);
    let microphone = typed!(format, listen(&device, config, pieces))?;
    microphone.play().map_err(failure)?;
    let speaker = speaker(queue).ok();
    Ok(Opened {
        cancellation: Cancellation::None,
        rate: speaker.as_ref().map(|(_, rate)| *rate),
        _running: Box::new((microphone, speaker)),
    })
}
