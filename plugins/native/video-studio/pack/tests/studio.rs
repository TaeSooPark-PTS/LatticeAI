//! Videos whose frames carry their own number as black and white squares, so that every frame that
//! comes back can be told apart.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Blob, BlobId, Completion, CompletionRequest, Content, ErrorCode, GraphNode, Host, HttpRequest,
    HttpResponse, LogLevel, Outcome, Pack, PackError, PackResult, StoreEntry, StoreOp, Subgraph,
};
use serde_json::{json, Value};
use video_studio_pack::tools::Tools;
use video_studio_pack::VideoStudio;

const WIDTH: usize = 128;
const HEIGHT: usize = 64;
const BITS: usize = 8;

/// A frame with its number in the uppermost rows and a scene pattern below.
fn painted(number: usize, scene: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity(WIDTH * HEIGHT * 3 / 2);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let bit = x / (WIDTH / BITS);
            raw.push(if y < HEIGHT / 8 {
                if number >> bit & 1 == 1 {
                    220
                } else {
                    30
                }
            } else {
                match scene % 3 {
                    0 => 40 + (x / 4) as u8,
                    1 => 170 + ((x + y) / 8 % 2) as u8 * 40,
                    _ => 90 + (y as u8),
                }
            });
        }
    }
    raw.resize(WIDTH * HEIGHT * 3 / 2, 128);
    raw
}

fn y4m(count: usize, rate: &str, scenes: &[usize]) -> Vec<u8> {
    let mut file = format!("YUV4MPEG2 W{WIDTH} H{HEIGHT} F{rate} Ip A1:1 C420jpeg\n").into_bytes();
    for number in 0..count {
        file.extend_from_slice(b"FRAME\n");
        let scene = scenes.iter().filter(|start| **start <= number).count();
        file.extend(painted(number, scene));
    }
    file
}

/// Number that a picture carries.
fn number_in(png: &[u8]) -> PackResult<usize> {
    let bad = |error: png::DecodingError| PackError::internal(error.to_string());
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .map_err(bad)?;
    let mut data = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut data).map_err(bad)?;
    let (width, height) = (info.width as usize, info.height as usize);
    Ok((0..BITS)
        .filter(|bit| {
            let x = (2 * bit + 1) * width / (2 * BITS);
            data[(height / 16 * width + x) * 3] > 127
        })
        .map(|bit| 1 << bit)
        .sum())
}

fn inline(outcome: &Outcome, name: &str) -> PackResult<Vec<u8>> {
    let file = outcome
        .files
        .iter()
        .find(|file| file.name == name)
        .ok_or_else(|| PackError::internal(format!("no file {name}")))?;
    match &file.content {
        Content::Inline(bytes) => Ok(bytes.0.clone()),
        Content::File(path) => {
            let bytes = std::fs::read(path).map_err(|e| PackError::internal(e.to_string()));
            drop(std::fs::remove_file(path));
            bytes
        }
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("studio-{}-{number}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn has_ffmpeg() -> bool {
    let found = Tools::find().is_ok();
    if !found {
        eprintln!("skipped: FFmpeg is not installed");
    }
    found
}

/// Encodes the numbered frames with FFmpeg.
fn encoded(count: usize, ending: &str, words: &[&str]) -> std::io::Result<Vec<u8>> {
    let folder = Folder::new()?;
    let (from, to) = (folder.0.join("a.y4m"), folder.0.join(format!("b.{ending}")));
    std::fs::write(&from, y4m(count, "30:1", &[40, 90]))?;
    let program = pack_confine::find_program(&["ffmpeg"]).unwrap_or_default();
    let done = Command::new(program)
        .args(["-v", "error", "-i"])
        .arg(&from)
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-shortest", "-c:a", "aac"])
        .args(words)
        .arg(&to)
        .output()?;
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    std::fs::read(&to)
}

fn host_with(name: &str, video: &[u8]) -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<VideoStudio>()?.file("video", name, "video/mp4", video))
}

/// Every second has a height of its own and begins with a short silence.
fn wav(seconds: usize) -> Vec<u8> {
    let rate = 8_000_u32;
    let count = seconds * rate as usize;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + 2 * count as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(rate.to_le_bytes());
    file.extend((2 * rate).to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend((2 * count as u32).to_le_bytes());
    for at in 0..count {
        let (second, within) = (at / rate as usize, at % rate as usize);
        let tone = 200.0 + 100.0 * second as f64;
        let loud = if within < rate as usize / 10 {
            0.0
        } else {
            9_000.0
        };
        let wave = (2.0 * std::f64::consts::PI * tone * at as f64 / f64::from(rate)).sin();
        file.extend(((wave * loud) as i16).to_le_bytes());
    }
    file
}

fn transcript() -> Value {
    let words = ["안녕하세요", "음", "오늘은", "예산을", "보겠습니다"];
    let words: Vec<Value> = words
        .iter()
        .enumerate()
        .map(|(n, text)| json!({"start_ms": n * 1_000 + 100, "end_ms": n * 1_000 + 1_000, "text": text}))
        .collect();
    json!([{"start_ms": 100, "end_ms": 5_000, "text": "안녕하세요 음 오늘은 예산을 보겠습니다", "words": words}])
}

fn refused(result: PackResult<Outcome>) -> PackError {
    match result {
        Err(error) => error,
        Ok(outcome) => panic!("it was not refused: {}", outcome.output),
    }
}

#[test]
fn plain_video_becomes_scenes_that_korean_words_find() -> PackResult<()> {
    let host = host_with("회의.y4m", &y4m(150, "30:1", &[40, 90]))?;
    let done = host.run::<VideoStudio>("index", json!({"transcript": transcript()}))?;
    let index = done.output["index"].clone();
    let starts: Vec<u64> = index["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|scene| scene["start_frame"].as_u64())
        .collect();
    assert_eq!(starts, [0, 40, 90]);
    assert_eq!(index["scenes"][0]["text"], "안녕하세요 음");
    assert_eq!(index["scenes"][2]["text"], "예산을 보겠습니다");
    for (number, scene) in index["scenes"].as_array().into_iter().flatten().enumerate() {
        let png = inline(&done, &format!("scene-{:04}.png", number + 1))?;
        assert_eq!(Some(number_in(&png)? as u64), scene["key_frame"].as_u64());
    }
    let host = MemoryHost::for_pack::<VideoStudio>()?;
    let hits = host.run::<VideoStudio>(
        "search",
        json!({"index": index, "query": "예산", "shows": [{"scene": 1, "text": "파란 그래프"}]}),
    )?;
    assert_eq!(hits.output["hits"][0]["scene"], 2);
    let hits = host.run::<VideoStudio>(
        "search",
        json!({"index": index, "query": "그래프", "shows": [{"scene": 1, "text": "파란 그래프"}]}),
    )?;
    assert_eq!(hits.output["hits"][0]["scene"], 1);
    let wrong = json!({"index": index, "query": "a", "shows": [{"scene": 9, "text": "x"}]});
    let error = refused(host.run::<VideoStudio>("search", wrong));
    assert_eq!(error.field.as_deref(), Some("/shows/0/scene"));
    Ok(())
}

#[test]
fn dialogue_is_deleted_and_moved_on_exact_frames() -> PackResult<()> {
    let video = y4m(150, "30:1", &[]);
    let host = host_with("talk.y4m", &video)?.file("sound", "talk.wav", "audio/wav", &wav(5));
    let plan = host.run::<VideoStudio>(
        "plan",
        json!({"transcript": transcript(), "edits": [
            {"op": "delete", "from": 1, "to": 1},
            {"op": "move", "from": 4, "to": 4, "before": 2},
        ]}),
    )?;
    let clips = plan.output["timeline"]["clips"].clone();
    let count = clips.as_array().map_or(0, Vec::len);
    assert_eq!(count, 3, "{clips}");
    let done = host.run::<VideoStudio>("render", json!({"timeline": plan.output["timeline"]}))?;
    let made = inline(&done, "edited.y4m")?;
    let head = made.iter().position(|b| *b == b'\n').unwrap_or(0) + 1;
    let frame = 6 + WIDTH * HEIGHT * 3 / 2;
    let numbers: Vec<u64> = made[head..]
        .chunks(frame)
        .map(|raw| {
            let row = &raw[6 + WIDTH * (HEIGHT / 16)..];
            (0..BITS)
                .filter(|bit| row[bit * 16 + 8] > 127)
                .map(|bit| 1 << bit)
                .sum()
        })
        .collect();
    let planned: Vec<u64> = clips
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|clip| {
            clip["start_frame"].as_u64().unwrap_or(0)..clip["end_frame"].as_u64().unwrap_or(0)
        })
        .collect();
    assert_eq!(numbers, planned);
    assert_eq!(done.output["frames"], planned.len());
    let sound = inline(&done, "edited.wav")?;
    let samples = (sound.len() - 44) / 2;
    assert!((samples as f64 / 8_000.0 - planned.len() as f64 / 30.0).abs() < 0.001);
    let text: Vec<&str> = plan.output["transcript"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|segment| segment["text"].as_str())
        .collect();
    assert_eq!(text, ["안녕하세요 보겠습니다", "오늘은 예산을"]);
    Ok(())
}

#[test]
fn a_timeline_belongs_to_one_video_and_real_frames() -> PackResult<()> {
    let video = y4m(150, "30:1", &[]);
    let host = host_with("a.y4m", &video)?.file("sound", "a.wav", "audio/wav", &wav(5));
    let edits = json!([{"op": "delete", "from": 0, "to": 0}]);
    let plan =
        host.run::<VideoStudio>("plan", json!({"transcript": transcript(), "edits": edits}))?;
    let mut timeline = plan.output["timeline"].clone();
    let other = host_with("b.y4m", &y4m(149, "30:1", &[]))?;
    let error = refused(other.run::<VideoStudio>("render", json!({"timeline": timeline})));
    assert_eq!(error.code, ErrorCode::Conflict);
    timeline["clips"][0]["start_pts"] = json!(7);
    let error = refused(host.run::<VideoStudio>("render", json!({"timeline": timeline})));
    assert_eq!(error.field.as_deref(), Some("/timeline/clips/0"));
    let silent = host_with("a.y4m", &video)?;
    let error = refused(
        silent.run::<VideoStudio>("plan", json!({"transcript": transcript(), "edits": edits})),
    );
    assert_eq!(error.field.as_deref(), Some("/inputs/sound"));
    let gone = json!([{"op": "delete", "from": 0, "to": 4}]);
    let error = refused(
        host.run::<VideoStudio>("plan", json!({"transcript": transcript(), "edits": gone})),
    );
    assert_eq!(error.code, ErrorCode::InvalidInput);
    Ok(())
}

#[test]
fn every_seek_in_compressed_video_lands_on_its_frame() -> Result<(), Box<dyn std::error::Error>> {
    if !has_ffmpeg() {
        return Ok(());
    }
    let uneven = "setpts=(N+floor(N/3)*2+0.3)/30/TB";
    let kinds: [(&str, &[&str]); 4] = [
        ("mp4", &["-g", "120", "-bf", "3"]),
        (
            "mov",
            &[
                "-vf",
                uneven,
                "-fps_mode",
                "passthrough",
                "-g",
                "50",
                "-bf",
                "2",
            ],
        ),
        ("ts", &["-g", "60", "-bf", "2"]),
        ("mkv", &["-g", "250", "-bf", "3"]),
    ];
    let (mut seeks, mut wrong) = (0, 0);
    for (ending, words) in kinds {
        let video = encoded(150, ending, words)?;
        let host = host_with(&format!("영상.{ending}"), &video)?;
        for wanted in [0_usize, 1, 2, 29, 59, 60, 61, 100, 119, 120, 148, 149] {
            let done = host.run::<VideoStudio>("frame", json!({"frame": wanted}))?;
            seeks += 1;
            wrong += usize::from(number_in(&inline(&done, "frame.png")?)? != wanted);
            let pts = done.output["pts"].clone();
            let again = host.run::<VideoStudio>("frame", json!({"pts": pts}))?;
            seeks += 1;
            wrong += usize::from(number_in(&inline(&again, "frame.png")?)? != wanted);
        }
        let done = host.run::<VideoStudio>("index", json!({}))?;
        let starts: Vec<u64> = done.output["index"]["scenes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|scene| scene["start_frame"].as_u64())
            .collect();
        assert_eq!(starts, [0, 40, 90], "{ending}");
        eprintln!("{ending}: decoder {}", done.output["decoder"]);
    }
    eprintln!("{seeks} seeks, {wrong} on a wrong frame");
    assert_eq!(wrong, 0);
    Ok(())
}

#[test]
fn compressed_video_is_rearranged_without_losing_a_frame() -> Result<(), Box<dyn std::error::Error>>
{
    if !has_ffmpeg() {
        return Ok(());
    }
    let video = encoded(150, "mp4", &["-g", "75", "-bf", "2"])?;
    let host = host_with("인터뷰.mp4", &video)?;
    let edits = json!([
        {"op": "keep_text", "text": "안녕하세요 오늘은 예산을 보겠습니다"},
        {"op": "move", "from": 0, "to": 0},
    ]);
    let plan =
        host.run::<VideoStudio>("plan", json!({"transcript": transcript(), "edits": edits}))?;
    let planned: Vec<usize> = plan.output["timeline"]["clips"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|clip| {
            let frame = |key: &str| clip[key].as_u64().unwrap_or(0) as usize;
            frame("start_frame")..frame("end_frame")
        })
        .collect();
    let done = host.run::<VideoStudio>("render", json!({"timeline": plan.output["timeline"]}))?;
    assert_eq!(done.output["has_sound"], true);
    let made = inline(&done, "edited.mp4")?;
    let result = host_with("edited.mp4", &made)?;
    for at in (0..planned.len()).step_by(9).chain([planned.len() - 1]) {
        let shown = result.run::<VideoStudio>("frame", json!({"frame": at}))?;
        assert_eq!(
            number_in(&inline(&shown, "frame.png")?)?,
            planned[at],
            "{at}"
        );
    }
    let past = json!({"frame": planned.len()});
    let error = refused(result.run::<VideoStudio>("frame", past));
    assert_eq!(error.code, ErrorCode::NotFound);
    Ok(())
}

/// An application that is busy: it takes its time for every frame it gets.
struct Busy {
    host: MemoryHost,
    pause: Duration,
    began: Instant,
    seen: std::sync::Mutex<Vec<(u64, u64)>>,
}

impl Host for Busy {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        self.host.blob_read(blob, offset, length)
    }
    fn graph_search(&self, q: &str, k: &[String], l: u32) -> PackResult<Vec<GraphNode>> {
        self.host.graph_search(q, k, l)
    }
    fn graph_node(&self, id: &str) -> PackResult<GraphNode> {
        self.host.graph_node(id)
    }
    fn graph_neighbors(&self, id: &str, r: &[String], l: u32) -> PackResult<Subgraph> {
        self.host.graph_neighbors(id, r, l)
    }
    fn document_open(&self, id: &str, stage: &str) -> PackResult<Blob> {
        self.host.document_open(id, stage)
    }
    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        self.host.http_fetch(request)
    }
    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>> {
        self.host.store_get(key)
    }
    fn store_scan(&self, p: &str, a: Option<&str>, l: u32) -> PackResult<Vec<StoreEntry>> {
        self.host.store_scan(p, a, l)
    }
    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        self.host.store_apply(operations)
    }
    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion> {
        self.host.model_complete(request)
    }
    fn cancelled(&self) -> bool {
        self.host.cancelled()
    }
    fn progress(&self, permille: u32, message: &str) {
        self.host.progress(permille, message);
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.host.log(level, message);
    }
    fn emit(&self, _topic: &str, payload: &Value) -> PackResult<()> {
        let png = payload["png"].as_str().unwrap_or_default();
        let png = base64::engine::general_purpose::STANDARD
            .decode(png)
            .map_err(|error| PackError::internal(error.to_string()))?;
        let frame = payload["frame"].as_u64().unwrap_or(0);
        assert_eq!(number_in(&png)? as u64, frame);
        let now = self.began.elapsed().as_millis() as u64;
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((frame, now));
        }
        std::thread::sleep(self.pause);
        Ok(())
    }
}

#[test]
fn a_busy_application_gets_the_newest_frame_and_no_backlog() -> PackResult<()> {
    let host = host_with("a.y4m", &y4m(90, "30:1", &[]))?;
    let busy = Busy {
        pause: Duration::from_millis(250),
        began: Instant::now(),
        seen: std::sync::Mutex::default(),
        host,
    };
    let request = busy.host.request("preview", json!({"seconds": 3}));
    let done = VideoStudio.invoke(&busy, &request)?;
    let out = &done.output;
    let (shown, skipped) = (out["shown"].as_u64(), out["skipped"].as_u64());
    eprintln!("{out}");
    assert_eq!(out["backlog"], 0);
    assert_eq!(
        shown.unwrap_or(0) + skipped.unwrap_or(0),
        90,
        "every frame is shown or skipped"
    );
    assert!(shown < Some(20) && skipped > Some(60), "{out}");
    let seen = busy.seen.into_inner().unwrap_or_default();
    assert!(seen.is_sorted_by(|a, b| a.0 < b.0));
    let first = seen.first().map_or(0, |seen| seen.1);
    for (frame, at) in &seen {
        let due = frame * 1_000 / 30;
        assert!(
            at - first < due + 150,
            "frame {frame} came {} ms late",
            at - first - due
        );
    }
    Ok(())
}

#[test]
fn wrong_questions_get_clear_errors() -> PackResult<()> {
    let host = host_with("a.y4m", &y4m(10, "25:1", &[]))?;
    for (input, code) in [
        (json!({}), ErrorCode::InvalidInput),
        (json!({"frame": 1, "ms": 1}), ErrorCode::InvalidInput),
        (json!({"frame": 10}), ErrorCode::NotFound),
        (json!({"pts": 11}), ErrorCode::NotFound),
        (json!({"ms": 400}), ErrorCode::NotFound),
    ] {
        let error = refused(host.run::<VideoStudio>("frame", input.clone()));
        assert_eq!(error.code, code, "{input}");
    }
    let shown = host.run::<VideoStudio>("frame", json!({"ms": 399, "max_width": 64}))?;
    assert_eq!(shown.output["frame"], 9);
    assert_eq!(shown.output["width"], 64);
    host.cancel();
    let error = refused(host.run::<VideoStudio>("index", json!({})));
    assert_eq!(error.code, ErrorCode::Cancelled);
    let mut cut = y4m(3, "25:1", &[]);
    cut.truncate(cut.len() - 5);
    let error = refused(host_with("cut.y4m", &cut)?.run::<VideoStudio>("index", json!({})));
    assert_eq!(error.code, ErrorCode::InvalidInput);
    if has_ffmpeg() {
        let error = refused(
            host_with("글.mp4", "이것은 영상이 아닙니다".as_bytes())?
                .run::<VideoStudio>("index", json!({})),
        );
        assert_eq!(error.code, ErrorCode::InvalidInput, "{error}");
    }
    Ok(())
}
