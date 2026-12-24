//! The add-on and final pictures in the real Blender, inside the sandbox and without a network.
//! Without Blender on this computer there is nothing to check here.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use blender_live_pack::render::{render, Checkpoint, Lease, Order, Settings};
use blender_live_pack::BlenderLive;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, ErrorCode, Outcome, OutputFile, PackError, PackResult};
use pack_confine::{run, Limits, Spec};
use serde_json::{json, Value};

type Checked = Result<(), Box<dyn std::error::Error>>;

const PROGRAM: &str = "/Applications/Blender.app/Contents/MacOS/Blender";

struct Prepared {
    result: Value,
    scene: Vec<u8>,
    empty: Vec<u8>,
}

/// Runs the add-on in Blender once and saves a small animation.
fn prepared(name: &str) -> Result<Option<Prepared>, Box<dyn std::error::Error>> {
    if !Path::new(PROGRAM).is_file() {
        eprintln!("Blender is not installed, so nothing was checked");
        return Ok(None);
    }
    let folder = std::env::temp_dir().join(format!("blender-live-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let folder = folder.canonicalize()?;
    std::fs::write(
        folder.join("live.py"),
        include_str!("../blender/lattice_live.py"),
    )?;
    std::fs::write(folder.join("test.py"), include_str!("add_on.py"))?;
    let place = |name: &str| folder.join(name).into_os_string();
    let mut args: Vec<std::ffi::OsString> = ["--background", "--factory-startup", "--offline-mode"]
        .map(Into::into)
        .to_vec();
    args.extend(["-noaudio".into(), "--python-exit-code".into(), "9".into()]);
    args.extend(["--python".into(), place("test.py"), "--".into()]);
    args.extend([place("live.py"), place("scene.blend")]);
    let done = run(&Spec {
        program: PathBuf::from(PROGRAM),
        args,
        cwd: folder.clone(),
        env: vec![
            ("HOME".into(), folder.clone().into()),
            ("TMPDIR".into(), folder.clone().into()),
        ],
        read: vec!["/Applications/Blender.app".into()],
        write: vec![folder.clone()],
        limits: Limits {
            cpu_ms: 600_000,
            wall_ms: 120_000,
            memory_mib: 8_192,
            ..Limits::default()
        },
        sparse_memory: true,
        ..Spec::default()
    })?;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let result = said.lines().find_map(|line| line.strip_prefix("RESULT "));
    let Some(result) = result else {
        let errors = String::from_utf8_lossy(&done.stderr);
        return Err(format!("{:?} {:?}\n{said}\n{errors}", done.ending, done.stop).into());
    };
    let prepared = Prepared {
        result: serde_json::from_str(result)?,
        scene: std::fs::read(folder.join("scene.blend"))?,
        empty: std::fs::read(folder.join("scene-empty.blend"))?,
    };
    std::fs::remove_dir_all(&folder)?;
    Ok(Some(prepared))
}

#[test]
fn the_add_on_does_what_the_protocol_says() -> Checked {
    let Some(Prepared { result, .. }) = prepared("add-on")? else {
        return Ok(());
    };
    let names = |scene: &Value| -> Vec<String> {
        let objects = scene["objects"].as_array().into_iter().flatten();
        objects.map(|object| object["name"].to_string()).collect()
    };
    assert_eq!(
        names(&result["scene"]),
        ["\"Camera\"", "\"Light\"", "\"큐브\""]
    );
    let moved = &result["moved"]["ok"]["objects"][2];
    assert_eq!(moved["location"], json!([1.0, 2.0, 3.0]));
    assert_eq!(moved["selected"], true);
    assert_eq!(result["moved"]["ok"]["active"], "큐브");
    assert_eq!(result["stale"]["error"]["code"], "conflict");
    assert_eq!(result["half"]["error"]["code"], "not_found");
    assert_eq!(result["text"]["error"]["code"], "invalid_input");
    assert_eq!(result["code"]["error"]["code"], "unsupported");
    assert_eq!(result["broken"]["error"]["code"], "invalid_input");
    assert_eq!(
        result["after"], result["moved"]["ok"],
        "a refused change changes nothing"
    );
    assert_eq!(
        result["rendered"]["ok"]["width"], 640,
        "{}",
        result["rendered"]
    );
    assert_ne!(result["engine"], "CYCLES");
    assert_ne!(result["samples"], 16);
    Ok(())
}

fn small() -> Settings {
    Settings {
        first: 1,
        last: 6,
        step: 1,
        width: 64,
        height: 36,
        samples: 4,
    }
}

fn host(scene: &[u8]) -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<BlenderLive>()?.file(
        "scene",
        "장면.blend",
        "application/x-blender",
        scene,
    ))
}

/// The compressed pixels of all pictures. Blender also writes how long it took, which differs.
fn pixels(files: &[OutputFile]) -> Vec<Vec<u8>> {
    let one = |file: &OutputFile| {
        let Content::Inline(Bytes(png)) = &file.content else {
            return Vec::new();
        };
        let (mut place, mut pixels) = (8, Vec::new());
        while let Some([a, b, c, d, kind @ ..]) = png.get(place..place + 8) {
            let length = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
            if kind == b"IDAT" {
                pixels.extend_from_slice(&png[place + 8..place + 8 + length]);
            }
            place += 12 + length;
        }
        pixels
    };
    files.iter().map(one).collect()
}

fn refused(result: PackResult<Outcome>) -> PackError {
    match result {
        Err(error) => error,
        Ok(outcome) => panic!("it was not refused: {}", outcome.output),
    }
}

/// A lease that is asked back once, after some time, and returns later.
struct Chat {
    began: Instant,
    from: Duration,
    until: Duration,
    asked: Cell<u32>,
}

impl Chat {
    fn new(from: u64, until: u64) -> Self {
        Self {
            began: Instant::now(),
            from: Duration::from_millis(from),
            until: Duration::from_millis(until),
            asked: Cell::new(0),
        }
    }
}

impl Lease for Chat {
    fn free(&self) -> bool {
        self.asked.set(self.asked.get() + 1);
        !(self.from..self.until).contains(&self.began.elapsed())
    }
}

#[test]
fn final_pictures_pause_and_continue() -> Checked {
    let Some(Prepared { scene, empty, .. }) = prepared("render")? else {
        return Ok(());
    };
    let host = host(&scene)?;
    let settings = json!({"first": 1, "last": 6, "width": 64, "height": 36, "samples": 4});
    let whole = host.run::<BlenderLive>("render", settings.clone())?;
    assert_eq!(whole.output["ended"], "finished");
    assert_eq!(whole.output["frames"], json!([1, 2, 3, 4, 5, 6]));
    assert_eq!(whole.output["missing"], json!(["벽.png"]));
    assert_eq!(whole.files.len(), 6);
    assert_ne!(pixels(&whole.files[..1]), pixels(&whole.files[5..]));

    let request = host.request("render", settings.clone());
    let order = |checkpoint, time| Order {
        scene: &request.blobs[0],
        settings: small(),
        checkpoint,
        time: Duration::from_secs(time),
    };
    let chat = Chat::new(0, 1_500);
    let paused = render(&host, &chat, order(None, 60))?;
    assert_eq!(paused.output["ended"], "finished");
    assert_eq!(paused.output["pauses"], 1);
    assert!(paused.output["paused_ms"].as_u64() >= Some(1_300));
    assert_eq!(pixels(&paused.files), pixels(&whole.files));

    let checkpoint = Checkpoint {
        schema: "lattice.blender-render.v1".into(),
        sha256: request.blobs[0].sha256.clone(),
        settings: small(),
        done: [1, 2, 3, 4].into(),
    };
    let rest = render(&host, &Chat::new(0, 0), order(Some(checkpoint.clone()), 60))?;
    assert_eq!(rest.output["frames"], json!([5, 6]));
    assert_eq!(pixels(&rest.files), pixels(&whole.files[4..]));
    let mut other = checkpoint;
    other.settings.samples = 5;
    let error = refused(render(&host, &Chat::new(0, 0), order(Some(other), 60)));
    assert_eq!(error.code, ErrorCode::Conflict);

    let error = refused(crate::host(&empty)?.run::<BlenderLive>("render", settings));
    assert_eq!(error.code, ErrorCode::NotFound, "{error}");
    let error = refused(
        crate::host("장면이 아님".as_bytes())?
            .run::<BlenderLive>("render", json!({"first": 1, "last": 1})),
    );
    assert_eq!(error.code, ErrorCode::InvalidInput, "{error}");
    Ok(())
}

#[test]
fn a_running_render_gives_way_at_once() -> Checked {
    let Some(Prepared { scene, .. }) = prepared("yield")? else {
        return Ok(());
    };
    let host = host(&scene)?;
    let request = host.request("render", json!({"first": 1, "last": 2}));
    let heavy = Settings {
        first: 1,
        last: 2,
        width: 4_096,
        height: 4_096,
        samples: 4_096,
        ..small()
    };
    let order = Order {
        scene: &request.blobs[0],
        settings: heavy,
        checkpoint: None,
        time: Duration::from_secs(6),
    };
    let began = Instant::now();
    let error = refused(render(&host, &Chat::new(2_500, 60_000), order));
    assert_eq!(error.code, ErrorCode::TimedOut);
    assert!(
        began.elapsed() < Duration::from_secs(9),
        "{:?}",
        began.elapsed()
    );
    Ok(())
}

#[test]
fn a_picture_that_cannot_pause_does_not_begin_during_a_chat() -> PackResult<()> {
    let host = host(b"BLENDER")?;
    let request = host.request("render", json!({"first": 3, "last": 3}));
    let order = Order {
        scene: &request.blobs[0],
        settings: Settings {
            first: 3,
            last: 3,
            ..small()
        },
        checkpoint: None,
        time: Duration::from_secs(5),
    };
    let error = refused(render(&host, &Chat::new(0, 60_000), order));
    assert_eq!(error.code, ErrorCode::Unavailable);
    let error = refused(host.run::<BlenderLive>(
        "render",
        json!({"first": 1, "last": 2, "device": "graphics"}),
    ));
    assert_eq!(error.field.as_deref(), Some("/device"));
    Ok(())
}
