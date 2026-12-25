//! Clips made here, of a bright leaf that moves over a cloth, and figures from other programs:
//! PyMatting for the shares, the evaluation of the DAVIS contest for the scores.

use std::path::Path;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, PackError, PackResult};
use serde::Deserialize;
use serde_json::{json, Value};
use video_matte_pack::alpha::shares;
use video_matte_pack::score::{outlines, overlap};
use video_matte_pack::{mask, VideoMatte};
use video_studio_pack::tools::Tools;

const VIDEO: &str = "video/x-yuv4mpeg";
const SIZE: (usize, usize) = (160, 120);
const FRAMES: usize = 12;

#[derive(Deserialize)]
struct Shares {
    width: usize,
    height: usize,
    colors: Vec<u8>,
    marks: String,
    expected: Vec<f32>,
}

#[derive(Deserialize)]
struct Scores {
    width: usize,
    height: usize,
    found: Vec<String>,
    truth: Vec<String>,
    overlap: f64,
    outline: f64,
}

#[derive(Deserialize)]
struct Reference {
    shares: Shares,
    scores: Scores,
}

fn failed(error: impl Into<Box<dyn std::error::Error>>) -> PackError {
    PackError::internal(error.into().to_string())
}

fn reference() -> PackResult<Reference> {
    serde_json::from_slice(include_bytes!("files/reference.json")).map_err(failed)
}

/// A gray value that changes from place to place, without a pattern.
fn cloth(x: i64, y: i64, seed: i64) -> f32 {
    let knot = |x: i64, y: i64| {
        let mixed = (x * 374_761_393 + y * 668_265_263 + seed * 144_269) & 0x7fff_ffff;
        let mixed = ((mixed ^ (mixed >> 13)) * 1_274_126_177) & 0x7fff_ffff;
        (mixed >> 8 & 0xff) as f32
    };
    let (left, top) = (x.div_euclid(6), y.div_euclid(6));
    let (right, low) = (x.rem_euclid(6) as f32 / 6.0, y.rem_euclid(6) as f32 / 6.0);
    let upper = knot(left, top) * (1.0 - right) + knot(left + 1, top) * right;
    let lower = knot(left, top + 1) * (1.0 - right) + knot(left + 1, top + 1) * right;
    upper * (1.0 - low) + lower * low
}

/// Whether the leaf is there, `step` frames after the start.
fn leaf(x: usize, y: usize, step: usize) -> bool {
    let across = x as f32 - 50.0 - 4.0 * step as f32;
    let down = y as f32 - 55.0 - step as f32;
    (across / 26.0).powi(2) + (down / 18.0).powi(2) < 1.0
}

/// One frame; `leaf` says where the leaf is, if anywhere.
fn painted(step: Option<usize>) -> Vec<u8> {
    let (width, height) = SIZE;
    let mut light = Vec::new();
    let mut colors = [Vec::new(), Vec::new()];
    for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
        let on = step.filter(|step| leaf(x, y, *step));
        let value = match on {
            Some(step) => {
                let (x, y) = (x as i64 - 4 * step as i64, y as i64 - step as i64);
                130.0 + 0.4 * cloth(x, y, 1)
            }
            None => 30.0 + 0.5 * cloth(x as i64, y as i64, 2),
        };
        light.push(value as u8);
        if x % 2 == 0 && y % 2 == 0 {
            colors[0].push(if on.is_some() { 90 } else { 140 });
            colors[1].push(if on.is_some() { 160 } else { 120 });
        }
    }
    let [blue, red] = colors;
    [light, blue, red].concat()
}

fn film(frames: impl Iterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut file =
        format!("YUV4MPEG2 W{} H{} F25:1 Ip A1:1 C420jpeg\n", SIZE.0, SIZE.1).into_bytes();
    for frame in frames {
        file.extend_from_slice(b"FRAME\n");
        file.extend(frame);
    }
    file
}

fn clip() -> Vec<u8> {
    film((0..FRAMES).map(|step| painted(Some(step))))
}

fn leaf_mask(step: usize) -> PackResult<Vec<u8>> {
    let marks: Vec<u8> = (0..SIZE.0 * SIZE.1)
        .map(|at| 255 * u8::from(leaf(at % SIZE.0, at / SIZE.0, step)))
        .collect();
    mask::write(SIZE, &marks, false)
}

fn cut(clip: &[u8], masks: &[(usize, Vec<u8>)], input: Value) -> PackResult<Outcome> {
    let mut host = MemoryHost::for_pack::<VideoMatte>()?.file("video", "leaf.y4m", VIDEO, clip);
    for (frame, mask) in masks {
        host = host.file("mask", &format!("mask-{frame:06}.png"), "image/png", mask);
    }
    host.run::<VideoMatte>("cut", input)
}

/// Reads a result and removes it from the folder.
fn bytes(outcome: &Outcome, name: &str) -> PackResult<Vec<u8>> {
    let file = outcome
        .files
        .iter()
        .find(|file| file.name == name)
        .ok_or_else(|| failed(format!("no {name}")))?;
    match &file.content {
        Content::Inline(bytes) => Ok(bytes.0.clone()),
        Content::File(path) => {
            let bytes = std::fs::read(path).map_err(failed)?;
            std::fs::remove_file(path).map_err(failed)?;
            Ok(bytes)
        }
    }
}

/// Shares of all frames in a plain gray video.
fn planes(file: &[u8]) -> Vec<Vec<bool>> {
    let start = file.iter().position(|byte| *byte == b'\n').unwrap_or(0) + 1;
    let pixels = SIZE.0 * SIZE.1;
    file[start..]
        .chunks_exact(6 + pixels * 3 / 2)
        .map(|frame| frame[6..6 + pixels].iter().map(|v| *v > 127).collect())
        .collect()
}

fn truth(step: usize) -> Vec<bool> {
    (0..SIZE.0 * SIZE.1)
        .map(|at| leaf(at % SIZE.0, at / SIZE.0, step))
        .collect()
}

fn refused(result: PackResult<Outcome>) -> Option<(ErrorCode, String)> {
    result.err().map(|error| (error.code, error.message))
}

#[test]
fn shares_are_those_of_a_direct_solution() -> PackResult<()> {
    let Shares {
        width,
        height,
        colors,
        marks,
        expected,
    } = reference()?.shares;
    let unknown: Vec<bool> = marks.bytes().map(|mark| mark == b'?').collect();
    let mut values: Vec<f32> = marks
        .bytes()
        .map(|mark| match mark {
            b'#' => 1.0,
            b'.' => 0.0,
            _ => 0.5,
        })
        .collect();
    shares(&colors, (width, height), &unknown, &mut values, 0.0, 20_000);
    let furthest = values
        .iter()
        .zip(&expected)
        .map(|(own, other)| (own - other).abs())
        .fold(0.0, f32::max);
    assert!(furthest < 0.01, "{furthest}");
    Ok(())
}

#[test]
fn scores_are_those_of_the_contest() -> PackResult<()> {
    let scores = reference()?.scores;
    let marks = |rows: &[String]| -> Vec<bool> {
        rows.iter()
            .flat_map(|row| row.bytes().map(|mark| mark == b'#'))
            .collect()
    };
    let (found, truth) = (marks(&scores.found), marks(&scores.truth));
    let size = (scores.width, scores.height);
    assert!((overlap(&found, &truth) - scores.overlap).abs() < 1e-9);
    let outline = outlines(&found, &truth, size);
    assert!(
        (outline - scores.outline).abs() < 1e-9,
        "{outline} {}",
        scores.outline
    );
    Ok(())
}

#[test]
fn a_leaf_marked_once_is_followed_both_ways() -> PackResult<()> {
    let clip = clip();
    for key in [0, 6] {
        let outcome = cut(&clip, &[(key, leaf_mask(key)?)], json!({"edge": "sharp"}))?;
        assert_eq!(outcome.output["frames"], FRAMES);
        assert_eq!(outcome.output["marked"], json!([key]));
        assert_eq!(outcome.output["lost"], json!([]));
        let found = planes(&bytes(&outcome, "matte.y4m")?);
        assert_eq!(found.len(), FRAMES);
        for (step, found) in found.iter().enumerate() {
            let score = overlap(found, &truth(step));
            assert!(score > 0.93, "marked {key}, frame {step}: {score}");
        }
    }
    Ok(())
}

#[test]
fn a_rectangle_is_enough_and_its_mask_can_be_used() -> PackResult<()> {
    let clip = clip();
    let place = json!({"frame": 2, "x": 28, "y": 34, "width": 62, "height": 46});
    let picked = MemoryHost::for_pack::<VideoMatte>()?
        .file("video", "leaf.y4m", VIDEO, &clip)
        .run::<VideoMatte>("pick", place.clone())?;
    let (size, marks) = mask::read(&bytes(&picked, "mask-000002.png")?)?;
    assert_eq!(size, SIZE);
    let score = overlap(&marks, &truth(2));
    assert!(score > 0.9, "{score}");
    assert!(mask::read(&bytes(&picked, "preview.png")?).is_ok());
    let direct = cut(&clip, &[], json!({"subject": place}))?;
    assert_eq!(direct.output["marked"], json!([2]));
    let found = planes(&bytes(&direct, "matte.y4m")?);
    let score = overlap(&found[FRAMES - 1], &truth(FRAMES - 1));
    assert!(score > 0.88, "{score}");
    Ok(())
}

#[test]
fn a_leaf_that_is_gone_is_told_and_a_second_mask_brings_it_back() -> PackResult<()> {
    let clip = film((0..FRAMES).map(|step| painted((!(4..8).contains(&step)).then_some(step))));
    let outcome = cut(&clip, &[(0, leaf_mask(0)?)], json!({"end_frame": 8}))?;
    assert_eq!(outcome.output["lost"], json!([4, 5, 6, 7]));
    let found = planes(&bytes(&outcome, "matte.y4m")?);
    assert!(overlap(&found[3], &truth(3)) > 0.93);
    assert!(found[4..].iter().flatten().all(|there| !there));
    let masks = [(1, leaf_mask(1)?), (10, leaf_mask(10)?)];
    let outcome = cut(&clip, &masks, json!({}))?;
    assert_eq!(outcome.output["marked"], json!([1, 10]));
    let found = planes(&bytes(&outcome, "matte.y4m")?);
    assert!(overlap(&found[8], &truth(8)) > 0.93);
    assert!(overlap(&found[11], &truth(11)) > 0.93);
    Ok(())
}

#[test]
fn a_part_keeps_its_place() -> PackResult<()> {
    let input = json!({"first_frame": 5, "end_frame": 9, "results": ["matte", "background"],
        "background": "#000000"});
    let outcome = cut(&clip(), &[(5, leaf_mask(5)?)], input)?;
    assert_eq!(outcome.output["first_frame"], 5);
    let found = planes(&bytes(&outcome, "matte.y4m")?);
    assert_eq!(found.len(), 4);
    assert!(overlap(&found[3], &truth(8)) > 0.93);
    let film = bytes(&outcome, "background.y4m")?;
    let start = film.iter().position(|byte| *byte == b'\n').unwrap_or(0) + 7;
    assert!(film[start] < 3, "the cloth is still there");
    let middle = film[start + 60 * SIZE.0 + 70];
    assert!(middle > 120, "the leaf is gone: {middle}");
    Ok(())
}

#[test]
fn a_cutout_has_the_shares_as_its_alpha() -> PackResult<()> {
    if Tools::find().is_err() {
        return Ok(());
    }
    let input = json!({"end_frame": 3, "results": ["cutout", "matte"]});
    let outcome = cut(&clip(), &[(0, leaf_mask(0)?)], input)?;
    let matte = bytes(&outcome, "matte.y4m")?;
    let folder = std::env::temp_dir().join(format!("matte-{}", std::process::id()));
    std::fs::create_dir_all(&folder).map_err(failed)?;
    let film = folder.join("cutout.mov");
    std::fs::write(&film, bytes(&outcome, "cutout.mov")?).map_err(failed)?;
    let alpha = alpha_of(&film);
    std::fs::remove_dir_all(&folder).map_err(failed)?;
    let alpha = alpha?;
    let start = matte.iter().position(|byte| *byte == b'\n').unwrap_or(0) + 1;
    let pixels = SIZE.0 * SIZE.1;
    assert_eq!(alpha.len(), 3 * pixels);
    let gray = matte[start..]
        .chunks_exact(6 + pixels * 3 / 2)
        .flat_map(|frame| &frame[6..6 + pixels]);
    let furthest = alpha.iter().zip(gray).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(furthest <= Some(2), "{furthest:?}");
    Ok(())
}

fn alpha_of(film: &Path) -> PackResult<Vec<u8>> {
    let done = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(film)
        .args(["-vf", "alphaextract,format=gray", "-f", "rawvideo", "-"])
        .output()
        .map_err(failed)?;
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(failed(String::from_utf8_lossy(&done.stderr)))
    }
}

#[test]
fn a_video_measured_against_itself_is_perfect() -> PackResult<()> {
    let clip = clip();
    let host = MemoryHost::for_pack::<VideoMatte>()?
        .file("found", "a.y4m", VIDEO, &clip)
        .file("truth", "b.y4m", VIDEO, &clip);
    let output = host.run::<VideoMatte>("measure", json!({}))?.output;
    assert_eq!(
        output,
        json!({"frames": FRAMES, "overlap": 1.0, "outline": 1.0, "difference": 0.0,
            "squared": 0.0, "flicker": 0.0})
    );
    let short = film((0..3).map(|step| painted(Some(step))));
    let host = MemoryHost::for_pack::<VideoMatte>()?
        .file("found", "a.y4m", VIDEO, &short)
        .file("truth", "b.y4m", VIDEO, &clip);
    let refusal = refused(host.run::<VideoMatte>("measure", json!({})));
    assert_eq!(refusal.map(|(code, _)| code), Some(ErrorCode::InvalidInput));
    Ok(())
}

#[test]
fn what_cannot_be_cut_is_refused() -> PackResult<()> {
    let clip = clip();
    let good = leaf_mask(0)?;
    let none = mask::write(SIZE, &vec![0; SIZE.0 * SIZE.1], false)?;
    let other = mask::write((8, 8), &[255; 64], false)?;
    let cases = [
        (vec![], json!({}), "mark the subject"),
        (vec![(0, none)], json!({}), "marks nothing"),
        (vec![(0, other)], json!({}), "8x8 pixels"),
        (vec![(99, good.clone())], json!({}), "not cut"),
        (vec![(0, good.clone())], json!({"end_frame": 99}), "0 to 11"),
        (
            vec![(0, good.clone())],
            json!({"background": "#12345g"}),
            "#00b140",
        ),
        (vec![(0, b"no picture".to_vec())], json!({}), "PNG"),
        (
            vec![(0, good.clone())],
            json!({"subject": {"x": 0, "y": 0, "width": 9, "height": 9}}),
            "has no mask",
        ),
        (
            vec![],
            json!({"subject": {"x": 150, "y": 0, "width": 40, "height": 9}}),
            "inside the picture",
        ),
    ];
    for (masks, input, words) in cases {
        let refusal = refused(cut(&clip, &masks, input.clone()));
        let fits = refusal
            .as_ref()
            .is_some_and(|(code, text)| *code == ErrorCode::InvalidInput && text.contains(words));
        assert!(fits, "{input}: {refusal:?}");
    }
    let host = MemoryHost::for_pack::<VideoMatte>()?
        .file("video", "leaf.y4m", VIDEO, &clip)
        .file("mask", "mask-0.png", "image/png", &good);
    host.cancel();
    let refusal = refused(host.run::<VideoMatte>("cut", json!({})));
    assert_eq!(refusal.map(|(code, _)| code), Some(ErrorCode::Cancelled));
    Ok(())
}
