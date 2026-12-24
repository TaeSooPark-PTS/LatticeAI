//! Final pictures from a saved file, made by a second Blender that runs in the background.
//!
//! The unit of work is one frame. Between frames, and in the middle of one, the work can stop for
//! something more important. Finished frames are never made twice.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{read_all, Blob, ErrorCode, Host, Outcome, PackError, PackResult};
use pack_confine::{find_program, run_with, ConfineError, Finished, Limits, Spec};
use serde::{Deserialize, Serialize};
use serde_json::json;

const SCRIPT: &str = include_str!("../blender/render.py");
const CHECKPOINT: &str = "lattice.blender-render.v1";
const MAC_PROGRAM: &str = "/Applications/Blender.app/Contents/MacOS/Blender";
const MAX_FRAMES: usize = 2_000;
const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;
/// Most bytes of pictures in one result.
const MAX_PICTURES: u64 = 900 * 1024 * 1024;
const LOOK: Duration = Duration::from_millis(50);

/// The right to use the processor or graphics card for a long time. The application lends it and
/// can ask for it back at any moment, for example while a chat answers.
pub trait Lease {
    fn free(&self) -> bool;
}

/// The processor needs no lease: the work uses half of its cores.
#[derive(Debug, Clone, Copy, Default)]
pub struct Processor;

impl Lease for Processor {
    fn free(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub first: i64,
    pub last: i64,
    #[serde(default = "one")]
    pub step: i64,
    #[serde(default = "usual_width")]
    pub width: u32,
    #[serde(default = "usual_height")]
    pub height: u32,
    #[serde(default = "usual_samples")]
    pub samples: u32,
}

fn one() -> i64 {
    1
}

fn usual_width() -> u32 {
    1_920
}

fn usual_height() -> u32 {
    1_080
}

fn usual_samples() -> u32 {
    128
}

/// What is finished. The next run continues from here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub schema: String,
    pub sha256: String,
    pub settings: Settings,
    pub done: BTreeSet<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// All frames are there.
    Finished,
    /// The time of this run is over.
    Time,
    /// The pictures of this run are as large as a result may be.
    Size,
}

#[derive(Debug, Serialize)]
struct Rendered {
    ended: Ended,
    frames: Vec<i64>,
    left: usize,
    /// How long the work stood still for something more important.
    paused_ms: u64,
    pauses: u32,
    /// Files that the scene names but does not contain, so they are not in the pictures.
    missing: Vec<String>,
    checkpoint: Checkpoint,
}

impl Settings {
    fn frames(&self) -> PackResult<Vec<i64>> {
        if self.last < self.first {
            return Err(PackError::invalid("is before the first frame").at("/last"));
        }
        let frames: Vec<i64> = (self.first..=self.last)
            .step_by(usize::try_from(self.step).unwrap_or(1).max(1))
            .take(MAX_FRAMES + 1)
            .collect();
        if frames.len() > MAX_FRAMES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("one job has at most {MAX_FRAMES} frames"),
            )
            .at("/last"));
        }
        Ok(frames)
    }
}

fn internal(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

fn program() -> PackResult<PathBuf> {
    let mac = PathBuf::from(MAC_PROGRAM);
    if mac.is_file() {
        return Ok(mac);
    }
    find_program(&["blender"]).ok_or_else(|| {
        PackError::new(
            ErrorCode::Unavailable,
            "Blender is not installed, or the application does not let packs start it",
        )
    })
}

/// The folder of a job inside the work folder of the pack. It disappears with the job.
struct Folder(PathBuf);

impl Folder {
    fn new() -> PackResult<Self> {
        let here = std::env::current_dir()
            .and_then(|here| here.canonicalize())
            .map_err(internal)?;
        for number in 0..1_000 {
            let folder = here.join(format!("render-{}-{number}", std::process::id()));
            match std::fs::create_dir(&folder) {
                Ok(()) => {
                    std::fs::create_dir(folder.join("done")).map_err(internal)?;
                    return Ok(Self(folder));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(internal(error)),
            }
        }
        Err(PackError::internal("no free name for a folder"))
    }

    fn picture(&self, frame: i64) -> PathBuf {
        self.0.join("done").join(format!("{frame:06}.png"))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Job<'a> {
    program: PathBuf,
    folder: Folder,
    settings: &'a Settings,
    until: Instant,
}

impl Job<'_> {
    fn spec(&self, frames: &[i64]) -> Spec {
        let folder = &self.folder.0;
        let threads = std::thread::available_parallelism().map_or(2, usize::from) / 2;
        let job = json!({
            "frames": frames,
            "width": self.settings.width,
            "height": self.settings.height,
            "samples": self.settings.samples,
            "threads": threads.max(1),
            "folder": folder.join("done"),
        });
        let mut args: Vec<std::ffi::OsString> = [
            "--background",
            "--factory-startup",
            "--disable-autoexec",
            "--offline-mode",
            "-noaudio",
        ]
        .map(Into::into)
        .to_vec();
        args.push(folder.join("scene.blend").into());
        args.extend(["--python-exit-code".into(), "9".into(), "--python".into()]);
        args.push(folder.join("render.py").into());
        args.extend(["--".into(), job.to_string().into()]);
        let mut read = Vec::new();
        if self.program.starts_with("/Applications") {
            read.push(PathBuf::from("/Applications/Blender.app"));
        } else if let Ok(real) = self.program.canonicalize() {
            read.extend(real.parent().map(Path::to_path_buf));
        }
        let left = self.until.saturating_duration_since(Instant::now());
        Spec {
            program: self.program.clone(),
            args,
            cwd: folder.clone(),
            env: vec![
                ("HOME".into(), folder.clone().into()),
                ("TMPDIR".into(), folder.clone().into()),
                ("BLENDER_USER_RESOURCES".into(), folder.join("user").into()),
                ("LANG".into(), "C.UTF-8".into()),
            ],
            read,
            write: vec![folder.clone()],
            limits: Limits {
                cpu_ms: 64 * 3_600_000,
                wall_ms: u64::try_from(left.as_millis()).unwrap_or(u64::MAX).max(1) + 5_000,
                memory_mib: 12_288,
                processes: 8,
                disk_mib: 8_192,
                output_bytes: 16 * 1024 * 1024,
            },
            sparse_memory: true,
            ..Spec::default()
        }
    }

    /// Frames of a list that are complete. Blender renames a picture only when it is.
    fn done(&self, frames: &[i64]) -> Vec<i64> {
        let done = |frame: &&i64| self.folder.picture(**frame).is_file();
        frames.iter().filter(done).copied().collect()
    }

    fn run(&self, frames: &[i64], stop: &dyn Fn() -> bool) -> PackResult<Finished> {
        run_with(&self.spec(frames), stop).map_err(|error| match error {
            ConfineError::Unavailable(_) | ConfineError::Start(_) => {
                PackError::new(ErrorCode::Unavailable, error.to_string())
            }
            ConfineError::Io(_) => internal(error),
        })
    }
}

/// Size of a PNG file.
fn size_of(png: &[u8]) -> Option<(u32, u32)> {
    let side = |from: usize| -> Option<u32> {
        let bytes = png.get(from..from + 4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    };
    png.starts_with(b"\x89PNG\r\n\x1a\n")
        .then(|| Some((side(16)?, side(20)?)))
        .flatten()
}

fn failed(finished: &Finished) -> PackError {
    let said = [finished.stdout.as_slice(), &finished.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    if said.contains("LATTICE no-camera") {
        return PackError::new(ErrorCode::NotFound, "the scene has no camera").at("/inputs/scene");
    }
    if let Some(stop) = finished.stop {
        let message = format!("Blender reached the limit for {}", stop.name());
        return PackError::new(ErrorCode::LimitExceeded, message);
    }
    let end: String = said
        .lines()
        .rev()
        .find(|line| line.contains("Error") || line.contains("error"))
        .unwrap_or("it gave no reason")
        .chars()
        .take(300)
        .collect();
    PackError::invalid(format!("Blender could not render the file: {end}")).at("/inputs/scene")
}

/// How one job is run.
pub struct Order<'a> {
    pub scene: &'a Blob,
    pub settings: Settings,
    pub checkpoint: Option<Checkpoint>,
    pub time: Duration,
}

/// Renders the frames that are left until the time is over.
pub fn render(host: &dyn Host, lease: &dyn Lease, order: Order<'_>) -> PackResult<Outcome> {
    let Order {
        scene,
        settings,
        checkpoint,
        time,
    } = order;
    let frames = settings.frames()?;
    let mut checkpoint = checkpoint.unwrap_or_else(|| Checkpoint {
        schema: CHECKPOINT.into(),
        sha256: scene.sha256.clone(),
        settings: settings.clone(),
        done: BTreeSet::new(),
    });
    if checkpoint.schema != CHECKPOINT
        || checkpoint.sha256 != scene.sha256
        || checkpoint.settings != settings
        || !checkpoint.done.iter().all(|frame| frames.contains(frame))
    {
        return Err(PackError::new(
            ErrorCode::Conflict,
            "belongs to another file or to other settings",
        )
        .at("/checkpoint"));
    }
    let left = |checkpoint: &Checkpoint| -> Vec<i64> {
        let open = frames
            .iter()
            .filter(|frame| !checkpoint.done.contains(frame));
        open.copied().collect()
    };
    if left(&checkpoint).is_empty() {
        return Err(
            PackError::new(ErrorCode::Conflict, "all frames are finished").at("/checkpoint"),
        );
    }
    // WHY: a single picture has no place to stop, so it does not begin while it would have to.
    if frames.len() == 1 && !lease.free() {
        return Err(PackError::new(
            ErrorCode::Unavailable,
            "a single picture cannot pause, so it has to wait until the chat has finished",
        ));
    }
    let until = Instant::now() + time;
    let job = Job {
        program: program()?,
        folder: Folder::new()?,
        settings: &settings,
        until,
    };
    let file = read_all(host, scene, MAX_FILE)?;
    std::fs::write(job.folder.0.join("scene.blend"), file).map_err(internal)?;
    std::fs::write(job.folder.0.join("render.py"), SCRIPT).map_err(internal)?;
    let (mut paused, mut pauses) = (Duration::ZERO, 0);
    let mut missing = BTreeSet::new();
    let mut made: Vec<i64> = Vec::new();
    let mut bytes = 0;
    let ended = loop {
        let open = left(&checkpoint);
        if open.is_empty() {
            break Ended::Finished;
        }
        if bytes > MAX_PICTURES {
            break Ended::Size;
        }
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        if Instant::now() >= until {
            break Ended::Time;
        }
        if !lease.free() {
            let began = Instant::now();
            while !lease.free() && !host.cancelled() && Instant::now() < until {
                std::thread::sleep(LOOK);
            }
            paused += began.elapsed();
            pauses += 1;
            continue;
        }
        let reported = Cell::new(0);
        let stopped = Cell::new(false);
        let finished = job.run(&open, &|| {
            let count = job.done(&open).len();
            if count > reported.replace(count) {
                let all = checkpoint.done.len() + count;
                host.progress((all * 1_000 / frames.len()) as u32, "render");
            }
            let stop = host.cancelled() || Instant::now() >= until || !lease.free();
            stopped.set(stopped.get() || stop);
            stop
        })?;
        for line in String::from_utf8_lossy(&finished.stdout).lines() {
            let name = line.split_once("LATTICE missing ").map(|(_, name)| name);
            missing.extend(name.and_then(|name| serde_json::from_str::<String>(name).ok()));
        }
        let new = job.done(&open);
        if !finished.succeeded() && !stopped.get() {
            return Err(failed(&finished));
        }
        if finished.succeeded() && new.len() < open.len() {
            return Err(failed(&finished));
        }
        for frame in new {
            let size = std::fs::metadata(job.folder.picture(frame)).map_err(internal)?;
            bytes += size.len();
            checkpoint.done.insert(frame);
            made.push(frame);
        }
    };
    if made.is_empty() {
        return Err(PackError::new(
            ErrorCode::TimedOut,
            "no frame was finished in this time; allow more seconds or fewer samples",
        )
        .at("/seconds"));
    }
    let mut outcome = Outcome::of(&Rendered {
        ended,
        left: left(&checkpoint).len(),
        paused_ms: u64::try_from(paused.as_millis()).unwrap_or(u64::MAX),
        pauses,
        missing: missing.into_iter().collect(),
        checkpoint,
        frames: made.clone(),
    })?;
    for frame in made {
        let png = std::fs::read(job.folder.picture(frame)).map_err(internal)?;
        if size_of(&png) != Some((settings.width, settings.height)) {
            return Err(PackError::internal(
                "Blender made a picture of another size",
            ));
        }
        outcome = outcome.with_file(&format!("frame-{frame:06}.png"), "image/png", png);
    }
    Ok(outcome)
}
