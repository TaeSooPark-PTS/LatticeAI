//! Pictures and video through the whole pack, and the graphics processor against the other one.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, PackError, PackResult};
use serde_json::{json, Value};
use video_color_pack::color::Space;
use video_color_pack::cube::Cube;
use video_color_pack::gpu::{render, LIMIT_MS};
use video_color_pack::grade::{Grade, Settings, ToneMap};
use video_color_pack::image::{quantize, read_png, write_png, Picture, Y4mReader};
use video_color_pack::VideoColor;

fn picture(width: usize, height: usize, deep: bool) -> Picture {
    let pixels = (0..width * height)
        .map(|index| {
            let (x, y) = ((index % width) as f32, (index / width) as f32);
            let (x, y) = (x / (width - 1) as f32, y / (height - 1) as f32);
            [
                x,
                y,
                (0.5 + 0.5 * (x * 37.0 + y * 23.0).sin()).clamp(0.0, 1.0),
            ]
        })
        .collect();
    Picture {
        width,
        height,
        pixels,
        alpha: None,
        deep,
    }
}

fn host(bytes: &[u8]) -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<VideoColor>()?.file("picture", "frame", "image/png", bytes))
}

fn bytes_of(outcome: &Outcome, index: usize) -> PackResult<Vec<u8>> {
    match outcome.files.get(index).map(|file| &file.content) {
        Some(Content::Inline(bytes)) => Ok(bytes.0.clone()),
        Some(Content::File(path)) => {
            let bytes = std::fs::read(path);
            drop(std::fs::remove_file(path));
            bytes.map_err(|error| PackError::internal(error.to_string()))
        }
        None => Err(PackError::internal("no file")),
    }
}

fn video(layout: &str, bytes_per_sample: usize, chroma: usize, frames: usize) -> Vec<u8> {
    let mut file = format!("YUV4MPEG2 W64 H48 F25:1 Ip A1:1 C{layout}\n").into_bytes();
    for frame in 0..frames {
        file.extend(b"FRAME\n");
        for index in 0..64 * 48 + 2 * chroma {
            let value = 40 + (index * 7 + frame * 31) % 150;
            let value = if index < 64 * 48 {
                value
            } else {
                118 + value / 8
            };
            if bytes_per_sample == 2 {
                file.extend((value as u16 * 4 + (index % 4) as u16).to_le_bytes());
            } else {
                file.push(value as u8);
            }
        }
    }
    file
}

#[test]
fn a_neutral_grade_keeps_every_byte() -> PackResult<()> {
    for deep in [false, true] {
        let file = write_png(&picture(97, 41, deep))?;
        let outcome = host(&file)?.run::<VideoColor>("grade", json!({}))?;
        assert_eq!(read_png(&bytes_of(&outcome, 0)?)?, read_png(&file)?);
    }
    for (layout, bytes, chroma) in [
        ("444", 1, 64 * 48),
        ("422", 1, 32 * 48),
        ("420mpeg2", 1, 32 * 24),
        ("420p10", 2, 32 * 24),
        ("444p10", 2, 64 * 48),
    ] {
        let file = video(layout, bytes, chroma, 3);
        let outcome = host(&file)?.run::<VideoColor>("grade", json!({}))?;
        assert_eq!(outcome.output["frames"], json!(3));
        let graded = bytes_of(&outcome, 0)?;
        assert_eq!(graded.len(), file.len());
        let changed = graded.iter().zip(&file).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "{layout}");
    }
    Ok(())
}

#[test]
fn color_spaces_come_back_through_a_file() -> PackResult<()> {
    let start = picture(64, 64, true);
    let file = write_png(&Picture {
        pixels: start
            .pixels
            .iter()
            .map(|pixel| pixel.map(|value| 0.2 + 0.6 * value))
            .collect(),
        ..start
    })?;
    let first = read_png(&file)?;
    for space in ["acescct", "slog3", "logc3", "vlog", "rec2020"] {
        let there = host(&file)?.run::<VideoColor>("grade", json!({"grade": {"output": space}}))?;
        let back = host(&bytes_of(&there, 0)?)?
            .run::<VideoColor>("grade", json!({"grade": {"input": space}}))?;
        let back = read_png(&bytes_of(&back, 0)?)?;
        let worst = first
            .pixels
            .iter()
            .flatten()
            .zip(back.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs() * 1_023.0)
            .fold(0.0, f32::max);
        eprintln!("rec709 to {space} and back: off by {worst:.3} of 1023 at most");
        assert!(worst < 0.5, "{space}: {worst}");
    }
    Ok(())
}

#[test]
fn baked_tables_match_the_exact_math() -> PackResult<()> {
    let settings = Settings {
        input: Space::Slog3,
        output: Space::Rec709,
        exposure: 0.3,
        contrast: 1.1,
        saturation: 1.15,
        tone_map: ToneMap::AcesFit,
        ..Settings::default()
    };
    let grade = Grade::new(settings, None)?;
    let cube = Cube::bake(65, |color| grade.apply(color));
    let mut errors: Vec<f32> = Vec::new();
    for r in 0..24 {
        for g in 0..24 {
            for b in 0..24 {
                // WHY: gray plus moderate color, the values that a camera really writes.
                let base = 0.1 + r as f32 / 23.0 * 0.6;
                let color = [
                    base,
                    base + (g as f32 - 11.5) * 0.006,
                    base + (b as f32 - 11.5) * 0.006,
                ];
                let (exact, baked) = (grade.apply(color), cube.apply(color));
                errors.extend(
                    exact
                        .iter()
                        .zip(baked)
                        .map(|(a, b)| (a.clamp(0.0, 1.0) - b.clamp(0.0, 1.0)).abs() * 255.0),
                );
            }
        }
    }
    errors.sort_by(f32::total_cmp);
    let at = |percent: usize| errors[(errors.len() - 1) * percent / 100];
    eprintln!(
        "65-point table: error {:.3} in the middle, {:.3} at 95 percent, {:.3} at 99, {:.1} at most, of 255",
        at(50),
        at(95),
        at(99),
        at(100)
    );
    assert!(at(50) < 0.1 && at(95) < 1.0);
    Ok(())
}

/// Runs only where a graphics processor is present.
#[test]
fn the_graphics_processor_agrees_and_stays_under_its_limit() -> PackResult<()> {
    let settings = Settings {
        input: Space::Logc3,
        tone_map: ToneMap::AcesFit,
        saturation: 1.2,
        ..Settings::default()
    };
    let grade = Grade::new(settings, None)?;
    let cube = Cube::bake(65, |color| grade.apply(color));
    let picture = picture(3_840, 2_160, true);
    let host = host(&[])?;
    let (data, cost) = match render(&host, &picture, &cube, 60) {
        Err(error) if error.code == ErrorCode::Unavailable => {
            eprintln!("not measured: {}", error.message);
            return Ok(());
        }
        done => done?,
    };
    let worst = picture
        .pixels
        .iter()
        .flat_map(|pixel| cube.apply(*pixel))
        .zip(&data)
        .map(|(value, byte)| quantize(value, 255.0).abs_diff(u16::from(*byte)))
        .max();
    eprintln!("4K on the GPU: {cost:?}, off by {worst:?} of 255 at most");
    assert_eq!(data.len(), picture.pixels.len() * 3);
    assert!(worst <= Some(1));
    assert!(cost.submissions > 1);
    if cost.measured_by_gpu {
        assert!(cost.longest_ms <= LIMIT_MS, "{}", cost.longest_ms);
    }
    Ok(())
}

#[test]
fn scopes_show_what_is_there() -> PackResult<()> {
    let bars = [
        [0.0, 0.0, 0.0],
        [0.75, 0.0, 0.0],
        [0.0, 0.75, 0.0],
        [1.0, 1.0, 1.0],
    ];
    let picture = Picture {
        width: 512,
        height: 64,
        pixels: (0..512 * 64).map(|index| bars[index % 512 / 128]).collect(),
        alpha: None,
        deep: false,
    };
    let outcome = host(&write_png(&picture)?)?.run::<VideoColor>("scopes", json!({}))?;
    let number = |value: &Value| value.as_f64().unwrap_or(f64::NAN);
    assert_eq!(number(&outcome.output["luma"]["clipped_low"]), 25.0);
    assert_eq!(number(&outcome.output["luma"]["clipped_high"]), 25.0);
    assert!((number(&outcome.output["red"]["mean"]) - 0.4375).abs() < 2e-3);
    let waveform = read_png(&bytes_of(&outcome, 0)?)?;
    let is_lit = |x: usize, level: f32| {
        let y = 8 + 255 - (level * 255.0).round() as usize;
        waveform.pixels[y * waveform.width + 8 + x][1] > 0.4
    };
    assert!(is_lit(60, 0.0) && is_lit(450, 1.0));
    assert!(is_lit(190, 0.2126 * 0.749) && !is_lit(190, 0.5));
    let scope = read_png(&bytes_of(&outcome, 2)?)?;
    let (cb, cr) = (-0.2126 * 0.749 / 1.8556, 0.749 * 0.7874 / 1.5748);
    let at = |value: f64| (256.0 + value * 496.0) as usize;
    let red = scope.pixels[at(-cr) * 512 + at(cb)];
    assert!(red[1] > 0.6, "{red:?}");
    Ok(())
}

#[test]
fn broken_files_are_refused() -> PackResult<()> {
    let mut cut = video("420mpeg2", 1, 32 * 24, 2);
    cut.truncate(cut.len() - 10);
    let png = write_png(&picture(16, 16, false))?;
    let empty = b"YUV4MPEG2 W0 H48 C420\n".to_vec();
    let bare = b"YUV4MPEG2 W64 H48 C420\n".to_vec();
    for bytes in [
        b"hello".to_vec(),
        Vec::new(),
        cut,
        png[..60].to_vec(),
        empty,
        bare,
    ] {
        let error = host(&bytes)?.run::<VideoColor>("grade", json!({})).err();
        assert_eq!(error.map(|error| error.code), Some(ErrorCode::InvalidInput));
    }
    let error = host(&png)?
        .run::<VideoColor>("scopes", json!({"frame": 1}))
        .err();
    assert_eq!(
        error.and_then(|error| error.field).as_deref(),
        Some("/frame")
    );
    let whole = video("444", 1, 64 * 48, 1);
    let reader = Y4mReader::new(&whole[..])?;
    assert_eq!(reader.format.frame_bytes(), 64 * 48 * 3);
    Ok(())
}
