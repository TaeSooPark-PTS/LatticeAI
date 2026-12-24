//! Works with the Blender that is open on this computer, through an add-on and a local socket,
//! and renders saved files in the background.

pub mod link;
pub mod render;
pub mod scene;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine;
use lattice_pack_sdk::{
    input, EffectRequest, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::link::{Link, Place, UsualPlace};
use crate::render::{render, Checkpoint, Order, Processor, Settings};
use crate::scene::Scene;

const ADD_ON: &str = include_str!("../blender/lattice_live.py");
const CHANGE: &str = "blender.change";
/// How often a watched scene is looked at.
const LOOK: Duration = Duration::from_millis(500);

/// The pack. `P` is where the add-on listens, which tests replace.
#[derive(Debug, Default)]
pub struct BlenderLive<P: Place = UsualPlace> {
    place: P,
}

#[derive(Deserialize)]
struct WatchInput {
    #[serde(default = "usual_time")]
    seconds: u64,
}

fn usual_time() -> u64 {
    30
}

#[derive(Deserialize)]
struct ChangeInput {
    revision: String,
    changes: Vec<Value>,
}

#[derive(Deserialize, Serialize)]
struct PreviewInput {
    #[serde(default)]
    look: Look,
    #[serde(default = "usual_side")]
    side: u32,
    #[serde(default = "usual_samples")]
    samples: u32,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Look {
    #[default]
    Solid,
    Rendered,
}

fn usual_side() -> u32 {
    480
}

fn usual_samples() -> u32 {
    8
}

#[derive(Deserialize)]
struct Picture {
    png: String,
    width: u32,
    height: u32,
    revision: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Device {
    #[default]
    Processor,
    Graphics,
}

#[derive(Deserialize)]
struct RenderInput {
    #[serde(flatten)]
    settings: Settings,
    #[serde(default)]
    checkpoint: Option<Checkpoint>,
    #[serde(default = "usual_slice")]
    seconds: u64,
    #[serde(default)]
    device: Device,
}

fn usual_slice() -> u64 {
    300
}

impl<P: Place> BlenderLive<P> {
    fn open(&self) -> PackResult<Link> {
        let path: PathBuf = self.place.socket();
        Link::open(&path)
    }

    /// Reports every difference as it happens, until the time is over.
    fn watch(&self, host: &dyn Host, input: &WatchInput) -> PackResult<Outcome> {
        let mut link = self.open()?;
        let until = Instant::now() + Duration::from_secs(input.seconds);
        let mut scene: Scene = link.call(host, "scene", json!({}))?;
        let mut differences = 0;
        while Instant::now() < until && !host.cancelled() {
            std::thread::sleep(LOOK.min(until.saturating_duration_since(Instant::now())));
            let now: Scene = match link.call(host, "scene", json!({})) {
                Ok(now) => now,
                Err(error) if error.code == ErrorCode::Cancelled => break,
                Err(error) => return Err(error),
            };
            if now.revision != scene.revision {
                differences += 1;
                host.emit("scene", &json!(now.since(&scene)))?;
                scene = now;
            }
        }
        Ok(Outcome::json(
            json!({"differences": differences, "scene": scene}),
        ))
    }

    fn change(&self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let input: ChangeInput = input(request)?;
        let before: Scene = self.open()?.call(host, "scene", json!({}))?;
        let stale = || {
            PackError::new(
                ErrorCode::Conflict,
                "the scene has changed since it was read",
            )
            .at("/revision")
        };
        if before.revision != input.revision {
            return Err(stale());
        }
        let count = input.changes.len();
        let file = if before.file.is_empty() {
            &before.scene
        } else {
            &before.file
        };
        let summary = if request.locale.starts_with("ko") {
            format!("열려 있는 Blender 장면 {file}에 변경 {count}개를 적용합니다. Blender에서 실행 취소할 수 있습니다.")
        } else {
            format!("Make {count} changes in the open Blender scene {file}. Blender can undo them.")
        };
        let grant = host.authorize(&EffectRequest {
            kind: CHANGE.into(),
            summary,
            payload: json!({"file": before.file, "scene": before.scene, "changes": input.changes}),
        })?;
        if grant.id.is_empty() {
            return Err(PackError::denied("this was not approved"));
        }
        let request = json!({"revision": input.revision, "changes": input.changes});
        let after: Scene = self
            .open()?
            .call(host, "change", request)
            .map_err(|error| {
                if error.code == ErrorCode::Conflict {
                    stale()
                } else {
                    error.at("/changes")
                }
            })?;
        Ok(Outcome::json(
            json!({"difference": after.since(&before), "scene": after}),
        ))
    }

    fn preview(&self, host: &dyn Host, input: &PreviewInput) -> PackResult<Outcome> {
        let picture: Picture = self.open()?.call(host, "preview", json!(input))?;
        let png = base64::engine::general_purpose::STANDARD
            .decode(&picture.png)
            .ok()
            .filter(|png| png.starts_with(b"\x89PNG"))
            .ok_or_else(|| PackError::new(ErrorCode::Unavailable, "Blender sent no picture"))?;
        let output = json!({
            "width": picture.width, "height": picture.height, "revision": picture.revision,
        });
        Ok(Outcome::json(output).with_file("preview.png", "image/png", png))
    }
}

fn add_on() -> Outcome {
    let sha256: String = Sha256::digest(ADD_ON.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Outcome::json(json!({"file": "lattice_live.py", "sha256": sha256})).with_file(
        "lattice_live.py",
        "text/x-python",
        ADD_ON.as_bytes().to_vec(),
    )
}

fn final_pictures(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: RenderInput = input(request)?;
    if input.device == Device::Graphics {
        return Err(PackError::new(
            ErrorCode::Unavailable,
            "the application cannot lend the graphics card to packs yet; use the processor",
        )
        .at("/device"));
    }
    let scene = request
        .blobs
        .iter()
        .find(|blob| blob.slot == "scene")
        .ok_or_else(|| PackError::invalid("a Blender file is needed").at("/inputs/scene"))?;
    let order = Order {
        scene,
        settings: input.settings,
        checkpoint: input.checkpoint,
        time: Duration::from_secs(input.seconds),
    };
    render(host, &Processor, order)
}

impl<P: Place> Pack for BlenderLive<P> {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "add_on" => Ok(add_on()),
            "scene" => self
                .open()?
                .call::<Scene>(host, "scene", json!({}))
                .and_then(|scene| Outcome::of(&scene)),
            "watch" => self.watch(host, &input(request)?),
            "change" => self.change(host, request),
            "preview" => self.preview(host, &input(request)?),
            "render" => final_pictures(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
