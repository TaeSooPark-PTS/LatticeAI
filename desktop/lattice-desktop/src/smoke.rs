//! `lattice-ai-native --smoke DIR`: opens, hides and reopens the real window without a person.
//!
//! It proves on each system what the headless tests cannot: a surface of the real graphics
//! backend, a tray that keeps the process alive without a window, and a window that comes back.
//! With `--smoke DIR QUESTION` it also asks the host that runs on this computer.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::futures::{stream, StreamExt};
use iced::window::Screenshot;
use iced::{Size, Task};
use lattice_ui_core::chat::Piece;
use lattice_ui_core::light::Light;

use crate::app::Message;
use crate::tray::Command;

/// How many nodes the measured graph has.
pub const NODES: usize = 50_000;
const ROUNDS: usize = 5;
const PAUSE: Duration = Duration::from_secs(3);

/// The directory for the pictures, when the run was asked for.
pub fn asked() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    (args.next()? == "--smoke").then(|| args.next().map(PathBuf::from))?
}

/// What to ask the host, when the run was asked for with a question.
pub fn question() -> Option<String> {
    asked()?;
    std::env::args().nth(3)
}

/// The size of an invented graph to look at by hand, from `--graph COUNT`.
pub fn sample() -> Option<usize> {
    let mut args = std::env::args().skip(1);
    (args.next()? == "--graph").then(|| args.next()?.parse().ok())?
}

/// Draws a picture before and after, so that the pictures do not hide what the rounds cost.
pub fn script() -> Task<Message> {
    let round = [
        Message::Hide { maximized: false },
        Message::Tray(Command::Open),
    ];
    let asks = question().map(|_| [Message::Send, Message::Shoot]);
    let steps: Vec<Message> = asks
        .into_iter()
        .flatten()
        .chain([Message::Shoot, Message::Measure(true)])
        .chain([Message::Shoot, Message::Measure(false)])
        .chain((0..ROUNDS).flat_map(|_| round.clone()))
        .chain([Message::Shoot, Message::Tray(Command::Quit)])
        .collect();
    let steps = stream::iter(steps).then(|step| async move {
        tokio::time::sleep(PAUSE).await;
        step
    });
    Task::stream(steps)
}

pub struct Smoke {
    dir: PathBuf,
    asked: Instant,
    shots: usize,
}

impl Smoke {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            asked: Instant::now(),
            shots: 0,
        }
    }

    pub fn asks_for_window(&mut self) {
        self.asked = Instant::now();
    }

    pub fn opened(&self, tray: bool) {
        let waited = self.asked.elapsed().as_millis();
        eprintln!("smoke: window after {waited} ms, tray {tray}");
    }

    pub fn drawn_by(&self, graphics: &str) {
        eprintln!("smoke: drawn by {graphics}");
    }

    pub fn shines(&self, light: Option<&Light>) {
        let mark = light.map(Light::mark);
        eprintln!("smoke: light {mark:?}");
    }

    pub fn heard(&self, pieces: &[Piece]) {
        eprintln!("smoke: after {:.0?} {pieces:?}", self.asked.elapsed());
    }

    pub fn answered(&self, trouble: Option<&str>) {
        let after = self.asked.elapsed();
        eprintln!("smoke: after {after:.0?} the answer ended, trouble {trouble:?}");
    }

    pub fn measured(&self, nodes: usize, frames: &[Instant]) {
        let mut waits: Vec<Duration> = frames.windows(2).map(|pair| pair[1] - pair[0]).collect();
        waits.sort_unstable();
        let (Some(middle), Some(slow)) = (
            waits.get(waits.len() / 2),
            waits.get(waits.len() * 99 / 100),
        ) else {
            eprintln!("smoke: {nodes} nodes, no frames");
            return;
        };
        let all: Duration = waits.iter().sum();
        let rate = waits.len() as f64 / all.as_secs_f64();
        eprintln!(
            "smoke: {nodes} nodes, {rate:.1} frames a second, middle {middle:.1?}, slowest 1% {slow:.1?}"
        );
    }

    pub fn hidden(&self, size: Size, position: Option<iced::Point>) {
        eprintln!("smoke: hidden, {size:?} at {position:?}");
    }

    pub fn shot(&mut self, picture: &Screenshot) {
        self.shots += 1;
        let path = self.dir.join(format!("shot-{}.png", self.shots));
        let Size { width, height } = picture.size;
        match keep(&path, &picture.rgba, width, height) {
            Ok(()) => eprintln!("smoke: {width}x{height} drawn to {}", path.display()),
            Err(error) => eprintln!("smoke: no picture: {error}"),
        }
    }
}

fn keep(path: &Path, rgba: &[u8], width: u32, height: u32) -> image::ImageResult<()> {
    image::save_buffer(path, rgba, width, height, image::ColorType::Rgba8)
}
