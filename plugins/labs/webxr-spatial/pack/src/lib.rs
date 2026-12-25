//! A graph that people walk through in a headset, or turn on a phone, and point at together.
//!
//! The graph leaves this computer sealed, over the owner's own network, and only what may leave
//! it. The secret is in the address that the others scan. What they point at passes this computer
//! sealed as well.

pub mod scene;
pub mod seal;
pub mod trial;

use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use lattice_pack_sdk::{
    input, read_all, Bytes, Confidentiality, ErrorCode, Host, Outcome, Pack, PackError, PackResult,
    Request, StoreOp,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::scene::{place, questions, Point, Question, Scene, MOST_NODES};
use crate::trial::{side, verdict, Mark, Sitting};

const MOST_TITLE: usize = 80;
const MOST_FOUND: u32 = 20;
const MOST_NEAR: u32 = 50;
const MOST_ANSWERS: u64 = 256 * 1024;
const SHARED: &str = "shared/";
const SITTING: &str = "sitting/";
const MOST_SHARED: usize = 32;

/// The pack.
#[derive(Debug, Default)]
pub struct WebxrSpatial;

#[derive(Deserialize)]
struct Wanted {
    query: String,
    nodes: usize,
}

#[derive(Serialize, Deserialize)]
struct Shared {
    secret: Bytes,
    questions: Vec<Question>,
}

fn encoded<T: Serialize>(value: &T) -> PackResult<Bytes> {
    let text = serde_json::to_vec(value);
    text.map(Bytes)
        .map_err(|error| PackError::internal(error.to_string()))
}

fn decoded<'a, T: Deserialize<'a>>(text: &'a [u8]) -> PackResult<T> {
    serde_json::from_slice(text).map_err(|error| PackError::internal(error.to_string()))
}

/// Walks outwards from what the search found. What must stay on this computer is left out.
fn walk(host: &dyn Host, wanted: &Wanted) -> PackResult<(Scene, usize)> {
    let mut points: Vec<Point> = Vec::new();
    let mut known: BTreeMap<String, Option<usize>> = BTreeMap::new();
    let mut lines = BTreeSet::new();
    let mut held = 0;
    let mut waiting: Vec<(String, usize)> = Vec::new();
    let mut add = |node: lattice_pack_sdk::GraphNode, waiting: &mut Vec<(String, usize)>| {
        if known.contains_key(&node.id) {
            return known[&node.id];
        }
        if node.label.confidentiality >= Confidentiality::LocalOnly {
            held += 1;
            known.insert(node.id, None);
            return None;
        }
        if points.len() >= wanted.nodes.min(MOST_NODES) {
            return None;
        }
        known.insert(node.id.clone(), Some(points.len()));
        waiting.push((node.id, points.len()));
        points.push(Point {
            title: node.title.chars().take(MOST_TITLE).collect(),
            kind: node.kind,
            deep: [0.0; 3],
            flat: [0.0; 3],
        });
        Some(points.len() - 1)
    };
    for node in host.graph_search(&wanted.query, &[], MOST_FOUND)? {
        add(node, &mut waiting);
    }
    let mut done = 0;
    while let Some((id, center)) = waiting.get(done).cloned() {
        done += 1;
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        let near = host.graph_neighbors(&id, &[], MOST_NEAR)?;
        let mut places: BTreeMap<String, usize> = near
            .nodes
            .into_iter()
            .filter_map(|node| Some((node.id.clone(), add(node, &mut waiting)?)))
            .collect();
        places.insert(id, center);
        for edge in near.edges {
            let ends = (places.get(&edge.source), places.get(&edge.target));
            if let (Some(one), Some(other)) = ends {
                if one != other {
                    lines.insert([*one.min(other), *one.max(other)]);
                }
            }
        }
    }
    let lines: Vec<_> = lines.into_iter().collect();
    let scene = Scene {
        points,
        lines,
        questions: Vec::new(),
    };
    Ok((scene, held))
}

fn share(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: Wanted = input(request)?;
    let (mut scene, held) = walk(host, &wanted)?;
    if scene.points.is_empty() {
        let text = "nothing that may leave this computer was found";
        return Err(PackError::new(ErrorCode::NotFound, text).at("/query"));
    }
    if host.store_scan(SHARED, None, 1_000)?.len() >= MOST_SHARED {
        let text = "there are many shared graphs; end one first";
        return Err(PackError::new(ErrorCode::LimitExceeded, text));
    }
    let count = scene.points.len();
    let (deep, flat) = (
        place(count, &scene.lines, false),
        place(count, &scene.lines, true),
    );
    for (point, (deep, flat)) in scene.points.iter_mut().zip(deep.into_iter().zip(flat)) {
        (point.deep, point.flat) = (deep, flat);
    }
    scene.questions = questions(count, &scene.lines, request.seed);
    let secret = seal::random::<32>()?;
    let name: String = seal::random::<32>()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let shared = Shared {
        secret: Bytes(secret.to_vec()),
        questions: scene.questions.clone(),
    };
    host.store_apply(&[StoreOp::Put {
        key: format!("{SHARED}{name}"),
        value: encoded(&shared)?,
        expected: Some(0),
    }])?;
    let sealed = seal::close(&secret, &encoded(&scene)?.0, seal::SCENE)?;
    let answer = json!({
        "nodes": count, "connections": scene.lines.len(), "held_back": held,
        "questions": scene.questions.len(),
        "nearby": {
            "box": name, "label": wanted.query, "file": 0,
            "fragment": format!("secret={}", URL_SAFE_NO_PAD.encode(secret)),
        },
    });
    Ok(Outcome::of(&answer)?.with_file("scene.sealed", "application/octet-stream", sealed))
}

fn marks(sitting: &Sitting, questions: &[Question]) -> Vec<Mark> {
    let mut asked = BTreeSet::new();
    sitting
        .answers
        .iter()
        .filter(|answer| answer.seconds > 0.0 && asked.insert(answer.question))
        .filter_map(|answer| {
            let question = questions.get(answer.question)?;
            Some(Mark {
                deep: question.deep,
                right: question.answer == answer.chosen,
                seconds: answer.seconds,
            })
        })
        .collect()
}

/// Adds sittings to those of before and compares both sides over all of them.
fn compare(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let shared = host.store_scan(SHARED, None, 1_000)?;
    let shared = shared
        .iter()
        .map(|entry| decoded::<Shared>(&entry.value.0))
        .collect::<PackResult<Vec<_>>>()?;
    let mut refused = 0;
    let mut added = BTreeMap::new();
    for blob in &request.blobs {
        let sealed = read_all(host, blob, MOST_ANSWERS)?;
        let mut sitting = None;
        for shared in &shared {
            if let Some(text) = seal::open(&shared.secret.0, &sealed, seal::ANSWERS)? {
                let read = serde_json::from_slice::<Sitting>(&text).ok();
                sitting = read.map(|read| (read, &shared.questions));
            }
        }
        let known = |id: &str| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit());
        match sitting {
            Some((sitting, questions)) if known(&sitting.id) => {
                let marks = marks(&sitting, questions);
                added.insert(format!("{SITTING}{}", sitting.id), encoded(&marks)?);
            }
            _ => refused += 1,
        }
    }
    let puts: Vec<_> = added
        .into_iter()
        .map(|(key, value)| StoreOp::Put {
            key,
            value,
            expected: None,
        })
        .collect();
    if !puts.is_empty() {
        host.store_apply(&puts)?;
    }
    let kept = host.store_scan(SITTING, None, 1_000)?;
    let mut marks: Vec<Mark> = Vec::new();
    for entry in &kept {
        marks.extend(decoded::<Vec<Mark>>(&entry.value.0)?);
    }
    let (deep, flat) = (side(&marks, true), side(&marks, false));
    Outcome::of(&json!({
        "verdict": verdict(&deep, &flat), "space": deep, "plane": flat,
        "sittings": kept.len(), "refused": refused,
    }))
}

/// Forgets every secret, so that no address of before opens anything again.
fn end(host: &dyn Host) -> PackResult<Outcome> {
    let shared = host.store_scan(SHARED, None, 1_000)?;
    let ended = shared.len();
    let gone: Vec<_> = shared
        .into_iter()
        .map(|entry| StoreOp::Delete {
            key: entry.key,
            expected: None,
        })
        .collect();
    if !gone.is_empty() {
        host.store_apply(&gone)?;
    }
    Outcome::of(&json!({"ended": ended}))
}

impl Pack for WebxrSpatial {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "share" => share(host, request),
            "compare" => compare(host, request),
            "end" => end(host),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
