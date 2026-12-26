//! Grades pictures and video, converts color spaces, and shows scopes.

pub mod color;
pub mod cube;
pub mod gpu;
pub mod grade;
pub mod image;
pub mod output;
pub mod scopes;

use lattice_pack_sdk::{
    input, read_all, Blob, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};

use crate::color::{Rgb, Space};
use crate::cube::{Cube, Table};
use crate::grade::{Grade, Settings};
use crate::image::{
    encode_png, quantize, read_png, shrink, write_png, BlobReader, Picture, Y4mReader,
};
use crate::output::{deliver, WorkFile};
use crate::scopes::{parade, statistics, vectorscope, waveform, Drawing, Statistics};

const PNG_MAGIC: &[u8] = b"\x89PNG";
const MAX_LUT_BYTES: u64 = 256 << 20;
const MAX_PNG_BYTES: u64 = 512 << 20;
const PREVIEW_TABLE: usize = 65;
const MAX_THREADS: usize = 4;

#[derive(Debug, Default)]
pub struct VideoColor;

#[derive(Deserialize)]
struct GradeInput {
    #[serde(default)]
    grade: Settings,
}

#[derive(Deserialize)]
struct BakeInput {
    #[serde(default)]
    grade: Settings,
    #[serde(default = "standard_size")]
    size: usize,
    #[serde(default)]
    title: Option<String>,
}

fn standard_size() -> usize {
    33
}

#[derive(Deserialize)]
struct ScopesInput {
    #[serde(default)]
    space: Space,
    #[serde(default)]
    frame: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Processor {
    #[default]
    Auto,
    Gpu,
    Cpu,
}

#[derive(Deserialize)]
struct PreviewInput {
    #[serde(default)]
    grade: Settings,
    #[serde(default)]
    frame: u64,
    #[serde(default = "standard_width")]
    max_width: usize,
    #[serde(default = "standard_duty")]
    duty_percent: u32,
    #[serde(default)]
    processor: Processor,
}

fn standard_width() -> usize {
    1_280
}

fn standard_duty() -> u32 {
    5
}

#[derive(Serialize)]
struct LutReport {
    kind: &'static str,
    size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    domain_min: [f64; 3],
    domain_max: [f64; 3],
    output_min: [f64; 3],
    output_max: [f64; 3],
    black: [f64; 3],
    middle: [f64; 3],
    white: [f64; 3],
}

#[derive(Serialize)]
struct Graded {
    width: usize,
    height: usize,
    frames: u64,
}

#[derive(Serialize)]
struct Baked {
    size: usize,
}

#[derive(Serialize)]
struct Previewed {
    width: usize,
    height: usize,
    processor: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu: Option<GpuReport>,
    /// Why the graphics processor was not used.
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback: Option<String>,
}

#[derive(Serialize)]
struct GpuReport {
    name: String,
    submissions: u32,
    longest_submission_ms: f64,
    total_ms: f64,
    measured_by_gpu: bool,
}

#[derive(Serialize)]
struct Scoped {
    width: usize,
    height: usize,
    #[serde(flatten)]
    statistics: Statistics,
}

impl Pack for VideoColor {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "inspect_lut" => {
                let cube = read_cube(host, request)?
                    .ok_or_else(|| PackError::invalid("a LUT is required").at("/inputs/lut"))?;
                Outcome::of(&inspect(&cube))
            }
            "bake" => {
                let input: BakeInput = input(request)?;
                let grade = Grade::new(input.grade, read_cube(host, request)?)?;
                let mut cube = Cube::bake(input.size, |color| grade.apply(color));
                cube.title = input.title;
                let mut outcome = Outcome::of(&Baked { size: input.size })?;
                let text = cube.write().into_bytes();
                outcome
                    .files
                    .push(deliver("grade.cube", "text/plain", text)?);
                Ok(outcome)
            }
            "grade" => {
                let input: GradeInput = input(request)?;
                let grade = Grade::new(input.grade.clone(), read_cube(host, request)?)?;
                let blob = picture_blob(request)?;
                if is_png(host, blob)? {
                    grade_picture(host, blob, &grade)
                } else {
                    grade_video(host, blob, &grade, &input.grade)
                }
            }
            "scopes" => {
                let input: ScopesInput = input(request)?;
                let picture = read_frame(host, picture_blob(request)?, input.space, input.frame)?;
                let mut outcome = Outcome::of(&Scoped {
                    width: picture.width,
                    height: picture.height,
                    statistics: statistics(&picture, input.space),
                })?;
                for (name, drawing) in [
                    ("waveform.png", waveform(&picture, input.space)),
                    ("parade.png", parade(&picture, input.space)),
                    ("vectorscope.png", vectorscope(&picture, input.space)),
                ] {
                    let Drawing {
                        width,
                        height,
                        data,
                    } = &drawing;
                    let file = encode_png(*width, *height, false, false, data)?;
                    outcome.files.push(deliver(name, "image/png", file)?);
                }
                Ok(outcome)
            }
            "preview" => preview(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

fn picture_blob(request: &Request) -> PackResult<&Blob> {
    request
        .blob("picture")
        .ok_or_else(|| PackError::invalid("a picture is required").at("/inputs/picture"))
}

fn is_png(host: &dyn Host, blob: &Blob) -> PackResult<bool> {
    let size = blob.size.min(PNG_MAGIC.len() as u64) as u32;
    Ok(size > 0 && host.blob_read(blob.id, 0, size)? == PNG_MAGIC)
}

fn read_cube(host: &dyn Host, request: &Request) -> PackResult<Option<Cube>> {
    let Some(blob) = request.blob("lut") else {
        return Ok(None);
    };
    let bytes = read_all(host, blob, MAX_LUT_BYTES)?;
    Cube::parse(&String::from_utf8_lossy(&bytes))
        .map(Some)
        .map_err(|error| error.at("/inputs/lut"))
}

fn read_frame(host: &dyn Host, blob: &Blob, space: Space, frame: u64) -> PackResult<Picture> {
    let missing = || PackError::invalid("the video has fewer frames").at("/frame");
    if is_png(host, blob)? {
        if frame > 0 {
            return Err(missing());
        }
        return read_png(&read_all(host, blob, MAX_PNG_BYTES)?);
    }
    let mut video = Y4mReader::new(BlobReader::new(host, blob)?)?;
    let format = video.format.clone();
    for _ in 0..frame {
        stop_if_cancelled(host)?;
        video.next_frame()?.ok_or_else(missing)?;
    }
    let raw = video.next_frame()?.ok_or_else(missing)?;
    Ok(format.to_picture(raw, space))
}

fn stop_if_cancelled(host: &dyn Host) -> PackResult<()> {
    if host.cancelled() {
        Err(PackError::new(ErrorCode::Cancelled, "stopped"))
    } else {
        Ok(())
    }
}

/// Changes all pixels, on a few threads so that the rest of the computer stays quick.
fn change_pixels(pixels: &mut [Rgb], change: impl Fn(Rgb) -> Rgb + Sync) {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_THREADS);
    let part = pixels.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for pixels in pixels.chunks_mut(part) {
            let change = &change;
            scope.spawn(move || {
                for pixel in pixels {
                    *pixel = change(*pixel);
                }
            });
        }
    });
}

fn grade_picture(host: &dyn Host, blob: &Blob, grade: &Grade) -> PackResult<Outcome> {
    let mut picture = read_png(&read_all(host, blob, MAX_PNG_BYTES)?)?;
    change_pixels(&mut picture.pixels, |color| grade.apply(color));
    let mut outcome = Outcome::of(&Graded {
        width: picture.width,
        height: picture.height,
        frames: 1,
    })?;
    let file = write_png(&picture)?;
    outcome
        .files
        .push(deliver("graded.png", "image/png", file)?);
    Ok(outcome)
}

fn grade_video(
    host: &dyn Host,
    blob: &Blob,
    grade: &Grade,
    settings: &Settings,
) -> PackResult<Outcome> {
    let mut video = Y4mReader::new(BlobReader::new(host, blob)?)?;
    let format = video.format.clone();
    let total = (blob.size / (format.frame_bytes() as u64 + 6)).max(1);
    let mut file = WorkFile::create()?;
    let mut raw = Vec::new();
    format
        .write_header(&mut raw)
        .map_err(|error| PackError::internal(error.to_string()))?;
    file.write(&raw)?;
    let mut frames = 0;
    while let Some(stored) = video.next_frame()? {
        stop_if_cancelled(host)?;
        let mut picture = format.to_picture(stored, settings.input);
        change_pixels(&mut picture.pixels, |color| grade.apply(color));
        format.from_picture(&picture, settings.output, &mut raw);
        file.write(b"FRAME\n")?;
        file.write(&raw)?;
        frames += 1;
        host.progress((frames * 1_000 / total).min(1_000) as u32, "grade");
    }
    if frames == 0 {
        return Err(PackError::invalid("the video has no frames"));
    }
    let mut outcome = Outcome::of(&Graded {
        width: format.width,
        height: format.height,
        frames,
    })?;
    outcome
        .files
        .push(file.deliver("graded.y4m", "video/x-yuv4mpeg")?);
    Ok(outcome)
}

fn preview(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: PreviewInput = input(request)?;
    let picture = read_frame(host, picture_blob(request)?, input.grade.input, input.frame)?;
    let mut picture = shrink(picture, input.max_width);
    let grade = Grade::new(input.grade, read_cube(host, request)?)?;
    let table = Cube::bake(PREVIEW_TABLE, |color| grade.apply(color));
    let (mut gpu, mut fallback) = (None, None);
    if input.processor != Processor::Cpu {
        match gpu::render(host, &picture, &table, input.duty_percent) {
            Ok(done) => gpu = Some(done),
            Err(error)
                if error.code == ErrorCode::Cancelled || input.processor == Processor::Gpu =>
            {
                return Err(error)
            }
            Err(error) => fallback = Some(error.message),
        }
    }
    let (data, cost) = match gpu {
        Some((data, cost)) => (data, Some(cost)),
        None => (on_processor(&mut picture, &table), None),
    };
    let rounded = |value: f64| (value * 1_000.0).round() / 1_000.0;
    let mut outcome = Outcome::of(&Previewed {
        width: picture.width,
        height: picture.height,
        processor: if cost.is_some() { "gpu" } else { "cpu" },
        gpu: cost.map(|cost| GpuReport {
            name: cost.adapter,
            submissions: cost.submissions,
            longest_submission_ms: rounded(cost.longest_ms),
            total_ms: rounded(cost.total_ms),
            measured_by_gpu: cost.measured_by_gpu,
        }),
        fallback,
    })?;
    let file = encode_png(picture.width, picture.height, false, false, &data)?;
    outcome
        .files
        .push(deliver("preview.png", "image/png", file)?);
    Ok(outcome)
}

fn on_processor(picture: &mut Picture, table: &Cube) -> Vec<u8> {
    change_pixels(&mut picture.pixels, |color| table.apply(color));
    picture
        .pixels
        .iter()
        .flat_map(|pixel| pixel.map(|value| quantize(value, 255.0) as u8))
        .collect()
}

fn inspect(cube: &Cube) -> LutReport {
    let (kind, size, colors) = match &cube.table {
        Table::One(colors) => ("1d", colors.len(), colors),
        Table::Three(size, colors) => ("3d", *size, colors),
    };
    let extreme = |pick: fn(f32, f32) -> f32| -> Rgb {
        std::array::from_fn(|channel| {
            colors
                .iter()
                .map(|color| color[channel])
                .reduce(pick)
                .unwrap_or_default()
        })
    };
    let gray = |part: f32| {
        cube.apply(std::array::from_fn(|channel| {
            cube.low[channel] + (cube.high[channel] - cube.low[channel]) * part
        }))
    };
    let rounded = |color: Rgb| color.map(|value| (f64::from(value) * 1e5).round() / 1e5 + 0.0);
    LutReport {
        kind,
        size,
        title: cube.title.clone(),
        domain_min: rounded(cube.low),
        domain_max: rounded(cube.high),
        output_min: rounded(extreme(f32::min)),
        output_max: rounded(extreme(f32::max)),
        black: rounded(gray(0.0)),
        middle: rounded(gray(0.5)),
        white: rounded(gray(1.0)),
    }
}
