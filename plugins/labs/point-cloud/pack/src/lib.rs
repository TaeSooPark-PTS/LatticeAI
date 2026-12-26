//! Keeps point clouds as tiles in the application, and hands them to the viewer piece by piece.

#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};

use lattice_pack_sdk::{
    export_pack, input, Blob, Bytes, ErrorCode, Host, Outcome, Pack, PackError, PackResult,
    Request, StoreOp,
};
use point_cloud::ply::Writer;
use point_cloud::tree::{self, Node};
use point_cloud::{build, Facts, Problem, Source, MOST_POINTS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Bytes that go to the store at once.
const AT_ONCE: usize = 2 * 1024 * 1024;
/// Bytes of tiles in one answer to the viewer.
const MOST_ANSWER: usize = 1_536 * 1024;
/// Bytes that one read may bring, below the limit of the host.
const MOST_READ: usize = 4 * 1024 * 1024;
const MOST_CROPPED: usize = 3_000_000;
const SCANNED: u32 = 32;

/// The pack.
#[derive(Debug, Default)]
pub struct PointCloud;

export_pack!(PointCloud);

#[derive(Deserialize)]
struct AddInput {
    name: Option<String>,
    most: Option<u64>,
}

#[derive(Deserialize)]
struct CloudInput {
    id: String,
}

#[derive(Deserialize)]
struct TilesInput {
    id: String,
    tiles: Vec<u32>,
}

#[derive(Deserialize)]
struct CropInput {
    id: String,
    lowest: [f64; 3],
    highest: [f64; 3],
    #[serde(default)]
    classes: Vec<u8>,
}

/// What the store keeps about a cloud.
#[derive(Serialize, Deserialize)]
struct Kept {
    name: String,
    facts: Facts,
    /// The tree in its short form.
    tree: Bytes,
}

impl Kept {
    fn nodes(&self) -> PackResult<Vec<Node>> {
        tree::lengthen(&self.tree.0).ok_or_else(|| PackError::internal("the tree is damaged"))
    }

    fn summary(&self, id: &str) -> Value {
        json!({
            "id": id,
            "name": self.name,
            "tiles": self.tree.0.len() / 3,
            "facts": self.facts,
        })
    }
}

fn cloud_key(id: &str) -> String {
    format!("cloud/{id}")
}

fn unfinished_key(id: &str) -> String {
    format!("unfinished/{id}")
}

fn tile_key(id: &str, tile: usize) -> String {
    format!("tile/{id}/{tile:06}")
}

/// The file of the run, read piece by piece.
struct File<'a> {
    host: &'a dyn Host,
    blob: &'a Blob,
    /// The answer of the host when it gave no bytes.
    refused: RefCell<Option<PackError>>,
    read: Cell<u64>,
}

impl Source for File<'_> {
    fn size(&self) -> u64 {
        self.blob.size
    }

    fn read(&self, at: u64, length: usize) -> Result<Vec<u8>, Problem> {
        if self.host.cancelled() {
            return Err(Problem::Stopped);
        }
        let mut bytes = Vec::with_capacity(length);
        while bytes.len() < length {
            let wanted = (length - bytes.len()).min(MOST_READ) as u32;
            let part = self
                .host
                .blob_read(self.blob.id, at + bytes.len() as u64, wanted)
                .map_err(|error| {
                    self.refused.replace(Some(error));
                    Problem::Stopped
                })?;
            if part.is_empty() {
                return Err(Problem::Damaged("it ends too early"));
            }
            bytes.extend(part);
        }
        self.read.set(self.read.get() + length as u64);
        let part = self.read.get() * 700 / (2 * self.blob.size.max(1));
        self.host.progress(part.min(700) as u32, "Reading points");
        Ok(bytes)
    }
}

/// Deletes the tiles of a cloud and what is known about it.
fn clear(host: &dyn Host, id: &str) -> PackResult<()> {
    let prefix = format!("tile/{id}/");
    loop {
        let entries = host.store_scan(&prefix, None, SCANNED)?;
        if entries.is_empty() {
            break;
        }
        let gone: Vec<StoreOp> = entries
            .into_iter()
            .map(|entry| StoreOp::Delete {
                key: entry.key,
                expected: None,
            })
            .collect();
        host.store_apply(&gone)?;
    }
    let gone = [cloud_key(id), unfinished_key(id)].map(|key| StoreOp::Delete {
        key,
        expected: None,
    });
    host.store_apply(&gone).map(|_| ())
}

/// Clears what a run left behind that was stopped halfway.
fn sweep(host: &dyn Host) -> PackResult<()> {
    for entry in host.store_scan("unfinished/", None, SCANNED)? {
        if let Some(id) = entry.key.strip_prefix("unfinished/") {
            clear(host, id)?;
        }
    }
    Ok(())
}

fn kept(host: &dyn Host, id: &str) -> PackResult<Option<Kept>> {
    host.store_get(&cloud_key(id))?
        .map(|entry| {
            serde_json::from_slice(&entry.value.0)
                .map_err(|_| PackError::internal("what is known about the cloud is damaged"))
        })
        .transpose()
}

fn known(host: &dyn Host, id: &str) -> PackResult<Kept> {
    kept(host, id)?.ok_or_else(|| {
        PackError::new(ErrorCode::NotFound, "there is no cloud with this id").at("/id")
    })
}

fn sort_into_store(host: &dyn Host, blob: &Blob, id: &str, most: u64) -> PackResult<Kept> {
    let file = File {
        host,
        blob,
        refused: RefCell::default(),
        read: Cell::default(),
    };
    let mut waiting = Vec::new();
    let (mut held, mut tiles, mut points) = (0, 0, 0u64);
    let answer = build(&file, most, &mut |node, dots| {
        let bytes = tree::pack(node, dots);
        held += bytes.len();
        points += dots.len() as u64;
        waiting.push(StoreOp::Put {
            key: tile_key(id, tiles),
            value: Bytes(bytes),
            expected: None,
        });
        tiles += 1;
        if held >= AT_ONCE {
            if host.cancelled() {
                return Err(Problem::Stopped);
            }
            host.store_apply(&waiting).map_err(|error| {
                file.refused.replace(Some(error));
                Problem::Stopped
            })?;
            waiting.clear();
            held = 0;
            let part = points * 290 / most.min(MOST_POINTS);
            host.progress(700 + part.min(290) as u32, "Sorting points");
        }
        Ok(())
    });
    let (facts, nodes) = answer.map_err(|problem| match problem {
        Problem::Stopped => file
            .refused
            .take()
            .unwrap_or_else(|| PackError::new(ErrorCode::Cancelled, "stopped")),
        other => PackError::invalid(other.to_string()),
    })?;
    host.store_apply(&waiting)?;
    Ok(Kept {
        name: String::new(),
        facts,
        tree: Bytes(tree::shorten(&nodes)),
    })
}

fn add(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: AddInput = input(request)?;
    let blob = request
        .blob("cloud")
        .ok_or_else(|| PackError::invalid("choose a LAS or PLY file"))?;
    let id = blob.sha256[..16.min(blob.sha256.len())].to_owned();
    if let Some(there) = kept(host, &id)? {
        return Ok(Outcome::json(there.summary(&id)));
    }
    sweep(host)?;
    host.store_apply(&[StoreOp::Put {
        key: unfinished_key(&id),
        value: Bytes(Vec::new()),
        expected: None,
    }])?;
    let most = wanted.most.unwrap_or(MOST_POINTS);
    let mut cloud = match sort_into_store(host, blob, &id, most) {
        Ok(cloud) => cloud,
        Err(error) => {
            clear(host, &id)?;
            return Err(error);
        }
    };
    let stem = blob
        .name
        .rsplit_once('.')
        .map_or(&*blob.name, |(stem, _)| stem);
    cloud.name = wanted.name.unwrap_or_else(|| stem.to_owned());
    let value = serde_json::to_vec(&cloud)
        .map(Bytes)
        .map_err(|error| PackError::internal(error.to_string()))?;
    host.store_apply(&[
        StoreOp::Put {
            key: cloud_key(&id),
            value,
            expected: None,
        },
        StoreOp::Delete {
            key: unfinished_key(&id),
            expected: None,
        },
    ])?;
    Ok(Outcome::json(cloud.summary(&id)))
}

fn list(host: &dyn Host) -> PackResult<Outcome> {
    let mut clouds = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let entries = host.store_scan("cloud/", after.as_deref(), SCANNED)?;
        let Some(last) = entries.last() else { break };
        after = Some(last.key.clone());
        for entry in entries {
            let cloud: Kept = serde_json::from_slice(&entry.value.0)
                .map_err(|_| PackError::internal("what is known about a cloud is damaged"))?;
            clouds.push(cloud.summary(entry.key.trim_start_matches("cloud/")));
        }
    }
    Ok(Outcome::json(json!({ "clouds": clouds })))
}

fn open(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let CloudInput { id } = input(request)?;
    let cloud = known(host, &id)?;
    let mut answer = cloud.summary(&id);
    answer["tree"] = json!(cloud.tree);
    Ok(Outcome::json(answer))
}

fn stored_tile(host: &dyn Host, id: &str, tile: usize) -> PackResult<Vec<u8>> {
    host.store_get(&tile_key(id, tile))?
        .map(|entry| entry.value.0)
        .ok_or_else(|| PackError::internal("a tile of the cloud is missing"))
}

fn tiles(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: TilesInput = input(request)?;
    let nodes = known(host, &wanted.id)?.nodes()?;
    let (mut found, mut size) = (Vec::new(), 0);
    for tile in &wanted.tiles {
        let index = *tile as usize;
        let node = nodes
            .get(index)
            .ok_or_else(|| PackError::invalid(format!("there is no tile {tile}")).at("/tiles"))?;
        let next = usize::from(node.count) * tree::stride(node.level);
        if size + next > MOST_ANSWER && !found.is_empty() {
            break;
        }
        size += next;
        let bytes = stored_tile(host, &wanted.id, index)?;
        found.push(json!({ "tile": tile, "points": Bytes(bytes) }));
    }
    Ok(Outcome::json(json!({ "tiles": found })))
}

fn crop(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let part: CropInput = input(request)?;
    if (0..3).any(|axis| part.lowest[axis] > part.highest[axis]) {
        return Err(PackError::invalid("the part ends before it starts").at("/highest"));
    }
    let cloud = known(host, &part.id)?;
    let frame = cloud.facts.frame;
    let nodes = cloud.nodes()?;
    let mut inside = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let from = frame.place(node.corner);
        let width = f64::from(node.width()) * frame.step;
        let apart =
            |axis: usize| from[axis] > part.highest[axis] || from[axis] + width < part.lowest[axis];
        if (0..3).any(apart) {
            continue;
        }
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        let bytes = stored_tile(host, &part.id, index)?;
        for (steps, paint) in tree::unpack(node, &bytes) {
            let at = frame.place(steps);
            let within =
                (0..3).all(|axis| (part.lowest[axis]..=part.highest[axis]).contains(&at[axis]));
            if within && (part.classes.is_empty() || part.classes.contains(&paint[3])) {
                inside.push((steps, paint));
            }
        }
        if inside.len() > MOST_CROPPED {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("the part has more than {MOST_CROPPED} points; choose a smaller one"),
            ));
        }
    }
    let mut writer = Writer::new(cloud.facts.paint, inside.len());
    for (steps, paint) in &inside {
        writer.add(frame.place(*steps), *paint);
    }
    Ok(
        Outcome::json(json!({ "points": inside.len(), "of": cloud.facts.kept })).with_file(
            "part.ply",
            "application/octet-stream",
            writer.finish(),
        ),
    )
}

fn forget(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let CloudInput { id } = input(request)?;
    known(host, &id)?;
    clear(host, &id)?;
    Ok(Outcome::json(json!({ "forgotten": id })))
}

impl Pack for PointCloud {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "add" => add(host, request),
            "list" => list(host),
            "open" => open(host, request),
            "tiles" => tiles(host, request),
            "crop" => crop(host, request),
            "forget" => forget(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
