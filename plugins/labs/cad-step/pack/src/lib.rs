//! Keeps designs and STEP models in the application, and writes STEP files that lose nothing.
//! The program runs apart from the application, because it holds a large kernel in C++.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use cad_kernel::Occt;
use cad_step::assembly::Copy as Placed;
use cad_step::check::{check, Checks, Parts};
use cad_step::formula::{Scalar, Sizes};
use cad_step::import::Left;
use cad_step::solid::Model;
use cad_step::tree::Design;
use cad_step::{export, import};
use lattice_pack_sdk::{
    export_pack, input, read_all, Bytes, ErrorCode, Host, Outcome, Pack, PackError, PackResult,
    Request, StoreOp,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Bytes of a model in one entry of the store.
const PIECE: usize = 2 * 1024 * 1024;
const MOST_STEP: u64 = 48 * 1024 * 1024;
/// Places that a picture of a model may have.
const MOST_PLACES: usize = 90_000;
const SCANNED: u32 = 100;

/// The pack.
#[derive(Debug, Default)]
pub struct CadStep;

export_pack!(CadStep);

/// Changes to a design that keep its features.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    #[serde(default)]
    sizes: BTreeMap<String, Scalar>,
    /// Part and feature, each with whether it is left out.
    #[serde(default)]
    off: Vec<(usize, usize, bool)>,
    /// Part and rounding, each with whether it is left out.
    #[serde(default)]
    rounds: Vec<(usize, usize, bool)>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.sizes.is_empty() && self.off.is_empty() && self.rounds.is_empty()
    }
}

#[derive(Deserialize)]
struct SaveInput {
    id: Option<String>,
    design: Design,
}

#[derive(Deserialize)]
struct AddInput {
    name: Option<String>,
}

#[derive(Deserialize)]
struct ModelInput {
    id: String,
}

#[derive(Deserialize)]
struct ChangeInput {
    id: String,
    #[serde(default)]
    changes: Changes,
}

/// What the store keeps about a model.
#[derive(Serialize, Deserialize)]
struct Kept {
    name: String,
    /// The features, for a design. A model from a file has none.
    design: Option<Design>,
    /// Entries of the store that hold the STEP file.
    pieces: usize,
    /// Things that the file said besides shape.
    left_out: BTreeMap<String, usize>,
}

struct Ready {
    model: Model,
    volumes: Vec<Vec<f64>>,
    idle: Vec<(String, String)>,
}

fn model_key(id: &str) -> String {
    format!("model/{id}")
}

fn piece_key(id: &str, piece: usize) -> String {
    format!("step/{id}/{piece:04}")
}

fn unfit(error: String) -> PackError {
    PackError::invalid(error)
}

fn known(host: &dyn Host, id: &str) -> PackResult<Kept> {
    let entry = host.store_get(&model_key(id))?.ok_or_else(|| {
        PackError::new(ErrorCode::NotFound, "there is no model with this id").at("/id")
    })?;
    serde_json::from_slice(&entry.value.0)
        .map_err(|_| PackError::internal("what is known about the model is damaged"))
}

fn keep(host: &dyn Host, id: &str, kept: &Kept) -> PackResult<()> {
    let value = serde_json::to_vec(kept).map_err(|error| PackError::internal(error.to_string()))?;
    host.store_apply(&[StoreOp::Put {
        key: model_key(id),
        value: Bytes(value),
        expected: None,
    }])
    .map(|_| ())
}

fn stored_step(host: &dyn Host, id: &str, pieces: usize) -> PackResult<Vec<u8>> {
    let mut text = Vec::new();
    for piece in 0..pieces {
        let entry = host
            .store_get(&piece_key(id, piece))?
            .ok_or_else(|| PackError::internal("a piece of the model is missing"))?;
        text.extend(entry.value.0);
    }
    Ok(text)
}

fn changed(mut design: Design, changes: Changes) -> PackResult<Design> {
    for (name, value) in changes.sizes {
        let own = design.parameters.iter_mut().find(|own| own.name == name);
        let own = own.ok_or_else(|| {
            unfit(format!("the design has no size “{name}”")).at("/changes/sizes")
        })?;
        own.value = value;
    }
    for (part, feature, off) in changes.off {
        let own = design.parts.get_mut(part);
        let own = own.and_then(|part| part.features.get_mut(feature));
        own.ok_or_else(|| unfit("the design has no such feature".to_owned()).at("/changes/off"))?
            .off = off;
    }
    for (part, round, off) in changes.rounds {
        let own = design.parts.get_mut(part);
        let own = own.and_then(|part| part.rounds.get_mut(round));
        own.ok_or_else(|| {
            unfit("the design has no such rounding".to_owned()).at("/changes/rounds")
        })?
        .off = off;
    }
    Ok(design)
}

fn built(design: &Design) -> PackResult<Ready> {
    let built = design.build_with(&Occt).map_err(unfit)?;
    Ok(Ready {
        model: built.model,
        volumes: built.volumes,
        idle: built.idle,
    })
}

fn ready(host: &dyn Host, id: &str, kept: &Kept) -> PackResult<Ready> {
    if let Some(design) = &kept.design {
        return built(design);
    }
    let text = stored_step(host, id, kept.pieces)?;
    let (model, _) = import::read(&text).map_err(PackError::internal)?;
    Ok(Ready {
        model,
        volumes: Vec::new(),
        idle: Vec::new(),
    })
}

/// Writes the model and reads it again. Nothing leaves the pack when the two differ.
fn written(model: &Model) -> PackResult<String> {
    let text = export::write(model);
    let (again, _) = import::read(text.as_bytes())
        .map_err(|error| PackError::internal(format!("the written file is damaged: {error}")))?;
    if again == *model {
        Ok(text)
    } else {
        Err(PackError::internal("the written file has another shape"))
    }
}

fn unit_name(millimetres: f64) -> String {
    let near = |own: f64| (millimetres - own).abs() < 1e-9 * own;
    let name = match () {
        () if near(1.0) => "mm",
        () if near(10.0) => "cm",
        () if near(1e3) => "m",
        () if near(25.4) => "in",
        () if near(304.8) => "ft",
        () => return format!("{millimetres} mm"),
    };
    name.to_owned()
}

/// Smallest and largest place of the lines, as far as edges show it.
fn extent(model: &Model, copies: &[Placed]) -> [[f64; 3]; 2] {
    let mut extent = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    let meet = |extent: &mut [[f64; 3]; 2], place: [f64; 3]| {
        for axis in 0..3 {
            extent[0][axis] = extent[0][axis].min(place[axis]);
            extent[1][axis] = extent[1][axis].max(place[axis]);
        }
    };
    for copy in copies {
        for edge in model.edges_of(&copy.bodies) {
            for place in model.trace(&model.edges[edge], 32) {
                meet(&mut extent, copy.motion.place(place));
            }
        }
    }
    if extent[0][0] > extent[1][0] {
        for place in &model.corners {
            meet(&mut extent, *place);
        }
    }
    extent
}

/// A volume with twelve digits, the part of it that is the same on every computer.
fn settled(volume: f64) -> f64 {
    format!("{volume:.11e}").parse().unwrap_or(volume)
}

fn facts(
    ready: &Ready,
    copies: &[Placed],
    (checks, bodies): (&Checks, &[Parts]),
    left_out: &Value,
) -> Value {
    let units = ready.model.units;
    let volumes: Vec<f64> = ready.volumes.iter().flatten().copied().collect();
    let extent = extent(&ready.model, copies);
    let shown: Vec<f64> = copies
        .iter()
        .flat_map(|copy| &copy.bodies)
        .filter_map(|body| volumes.get(*body).copied().map(settled))
        .collect();
    let idle: Vec<Value> = ready
        .idle
        .iter()
        .map(|(part, feature)| json!({ "part": part, "feature": feature }))
        .collect();
    json!({
        "unit": unit_name(units.length),
        "bodies": bodies.iter().take(200).collect::<Vec<_>>(),
        "count": bodies.len(),
        "copies": copies.len(),
        "volumes": shown.iter().take(200).collect::<Vec<_>>(),
        "lowest": extent[0],
        "highest": extent[1],
        "sound": checks.sound(),
        "checks": checks,
        "idle": idle,
        "left_out": left_out,
    })
}

fn told(id: &str, kept: &Kept, ready: &Ready, copies: &[Placed]) -> Value {
    let (checks, bodies) = check(&ready.model);
    json!({
        "id": id,
        "name": kept.name,
        "editable": kept.design.is_some(),
        "facts": facts(ready, copies, (&checks, &bodies), &json!(kept.left_out)),
    })
}

fn save(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: SaveInput = input(request)?;
    let ready = built(&wanted.design).map_err(|error| error.at("/design"))?;
    let id = match wanted.id {
        Some(id) => {
            if known(host, &id)?.design.is_none() {
                return Err(unfit("a model from a file has no features".to_owned()).at("/id"));
            }
            id
        }
        None => fresh(host)?,
    };
    let kept = Kept {
        name: wanted.design.name.clone(),
        design: Some(wanted.design),
        pieces: 0,
        left_out: BTreeMap::new(),
    };
    let told = told(&id, &kept, &ready, &copies(&ready)?);
    keep(host, &id, &kept)?;
    Ok(Outcome::json(told))
}

fn copies(ready: &Ready) -> PackResult<Vec<Placed>> {
    ready.model.copies().map_err(unfit)
}

/// The next id for a design.
fn fresh(host: &dyn Host) -> PackResult<String> {
    let mut largest = 0;
    for (id, _) in all(host)? {
        let number = id.strip_prefix("design-").and_then(|own| own.parse().ok());
        largest = largest.max(number.unwrap_or(0));
    }
    Ok(format!("design-{}", largest + 1u32))
}

fn left_name(left: Left) -> String {
    let name = match left {
        Left::Colours => "colours",
        Left::Placements => "placements",
        Left::Measures => "measures",
        Left::Meshes => "meshes",
        Left::Wires => "wires",
    };
    name.to_owned()
}

fn add(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: AddInput = input(request)?;
    let blob = request
        .blob("step")
        .ok_or_else(|| PackError::invalid("choose a STEP file"))?;
    let text = read_all(host, blob, MOST_STEP)?;
    let (model, others) = import::read(&text).map_err(unfit)?;
    drop(text);
    let text = written(&model)?;
    let stem = blob.name.rsplit_once('.').map_or(&*blob.name, |own| own.0);
    let own = Some(model.name.clone()).filter(|own| !own.trim().is_empty());
    let kept = Kept {
        name: wanted.name.or(own).unwrap_or_else(|| stem.to_owned()),
        design: None,
        pieces: text.len().div_ceil(PIECE),
        left_out: others
            .into_iter()
            .map(|(left, count)| (left_name(left), count))
            .collect(),
    };
    let id = blob.sha256[..16.min(blob.sha256.len())].to_owned();
    for (index, piece) in text.as_bytes().chunks(PIECE).enumerate() {
        host.store_apply(&[StoreOp::Put {
            key: piece_key(&id, index),
            value: Bytes(piece.to_vec()),
            expected: None,
        }])?;
    }
    let ready = Ready {
        model,
        volumes: Vec::new(),
        idle: Vec::new(),
    };
    keep(host, &id, &kept)?;
    Ok(Outcome::json(told(&id, &kept, &ready, &copies(&ready)?)))
}

fn all(host: &dyn Host) -> PackResult<Vec<(String, Kept)>> {
    let mut models = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let entries = host.store_scan("model/", after.as_deref(), SCANNED)?;
        let Some(last) = entries.last() else {
            return Ok(models);
        };
        after = Some(last.key.clone());
        for entry in entries {
            let kept = serde_json::from_slice(&entry.value.0)
                .map_err(|_| PackError::internal("what is known about a model is damaged"))?;
            models.push((entry.key.trim_start_matches("model/").to_owned(), kept));
        }
    }
}

fn list(host: &dyn Host) -> PackResult<Outcome> {
    let models: Vec<Value> = all(host)?
        .iter()
        .map(|(id, kept)| json!({ "id": id, "name": kept.name, "editable": kept.design.is_some() }))
        .collect();
    Ok(Outcome::json(json!({ "models": models })))
}

fn wanted(host: &dyn Host, request: &Request) -> PackResult<(String, Kept)> {
    let ChangeInput { id, changes } = input(request)?;
    let mut kept = known(host, &id)?;
    let changes_nothing = changes.is_empty();
    kept.design = match kept.design {
        Some(design) => Some(changed(design, changes)?),
        None if changes_nothing => None,
        None => {
            let error = "a model from a file has no sizes or features to change";
            return Err(unfit(error.to_owned()).at("/changes"));
        }
    };
    Ok((id, kept))
}

/// The edges as places, 3 numbers of 4 bytes each, from the lowest corner of the model, and
/// whether every edge is there.
fn lines(model: &Model, copies: &[Placed]) -> (Vec<u32>, Bytes, bool) {
    let lowest = extent(model, copies)[0];
    let edges: Vec<Vec<usize>> = copies
        .iter()
        .map(|copy| model.edges_of(&copy.bodies))
        .collect();
    let all: usize = edges.iter().map(Vec::len).sum();
    let mut steps = 48;
    let traces = loop {
        let traces: Vec<_> = model
            .edges
            .iter()
            .map(|edge| model.trace(edge, steps))
            .collect();
        let places: usize = edges.iter().flatten().map(|edge| traces[*edge].len()).sum();
        if places <= MOST_PLACES || steps <= 3 {
            break traces;
        }
        steps /= 2;
    };
    let (mut counts, mut bytes, mut held) = (Vec::new(), Vec::new(), 0);
    let shown = copies.iter().zip(&edges);
    for (copy, edge) in shown.flat_map(|(copy, own)| own.iter().map(move |edge| (copy, *edge))) {
        let trace = &traces[edge];
        held += trace.len();
        if held > MOST_PLACES {
            break;
        }
        counts.push(trace.len() as u32);
        for place in trace {
            let place = copy.motion.place(*place);
            for axis in 0..3 {
                bytes.extend(((place[axis] - lowest[axis]) as f32).to_le_bytes());
            }
        }
    }
    let whole = counts.len() == all;
    (counts, Bytes(bytes), whole)
}

/// Features of a design with the sizes that its parameters have now.
fn tree(design: &Design) -> PackResult<Value> {
    let sizes = Sizes::new(&design.parameters).map_err(unfit)?;
    let mut parameters = Vec::new();
    for own in &design.parameters {
        parameters.push(json!({
            "name": own.name,
            "formula": match &own.value {
                Scalar::Formula(text) => json!(text),
                Scalar::Number(_) => Value::Null,
            },
            "value": sizes.named(&own.name).map_err(unfit)?,
        }));
    }
    let parts: Vec<Value> = design
        .parts
        .iter()
        .map(|part| {
            let features: Vec<Value> = part
                .features
                .iter()
                .map(|own| json!({ "name": own.name, "work": own.work, "off": own.off }))
                .collect();
            let rounds: Vec<Value> = part
                .rounds
                .iter()
                .map(|own| json!({ "name": own.name, "kind": own.kind, "off": own.off }))
                .collect();
            json!({
                "name": part.name,
                "kind": part.kind,
                "features": features,
                "minus": part.minus,
                "rounds": rounds,
            })
        })
        .collect();
    let places = design.places.iter();
    let places: Vec<&String> = places
        .map(|own| own.name.as_ref().unwrap_or(&own.part))
        .collect();
    Ok(json!({ "parameters": parameters, "parts": parts, "places": places }))
}

fn draw(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let (id, kept) = wanted(host, request)?;
    let ready = match ready(host, &id, &kept) {
        Err(error) if error.code == ErrorCode::InvalidInput => {
            let problem = json!({ "id": id, "name": kept.name, "problem": error.message });
            return Ok(Outcome::json(problem));
        }
        other => other?,
    };
    let copies = copies(&ready)?;
    let mut answer = told(&id, &kept, &ready, &copies);
    let (counts, places, whole) = lines(&ready.model, &copies);
    answer["whole"] = json!(whole);
    answer["counts"] = json!(counts);
    answer["places"] = json!(places);
    answer["tree"] = match &kept.design {
        Some(design) => tree(design)?,
        None => Value::Null,
    };
    Ok(Outcome::json(answer))
}

fn change(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let (id, kept) = wanted(host, request)?;
    let ready = ready(host, &id, &kept)?;
    let told = told(&id, &kept, &ready, &copies(&ready)?);
    keep(host, &id, &kept)?;
    Ok(Outcome::json(told))
}

fn open(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let ModelInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let ready = ready(host, &id, &kept)?;
    let mut answer = told(&id, &kept, &ready, &copies(&ready)?);
    answer["design"] = json!(kept.design);
    Ok(Outcome::json(answer))
}

/// A name that every system takes for a file.
fn file_name(name: &str) -> String {
    let fits = |letter: char| letter.is_alphanumeric() || " -_.".contains(letter);
    let own: String = name.chars().filter(|own| fits(*own)).take(60).collect();
    let own = own.trim_matches([' ', '.']);
    format!("{}.step", if own.is_empty() { "model" } else { own })
}

fn write(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let ModelInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let ready = ready(host, &id, &kept)?;
    let told = told(&id, &kept, &ready, &copies(&ready)?);
    if told["facts"]["sound"] != json!(true) && kept.design.is_some() {
        return Err(PackError::internal(
            "the design gave a body that is not closed",
        ));
    }
    let text = written(&ready.model)?;
    Ok(Outcome::json(told).with_file(
        &file_name(&kept.name),
        "application/octet-stream",
        text.into_bytes(),
    ))
}

fn forget(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let ModelInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let mut gone = vec![model_key(&id)];
    gone.extend((0..kept.pieces).map(|piece| piece_key(&id, piece)));
    let gone: Vec<StoreOp> = gone
        .into_iter()
        .map(|key| StoreOp::Delete {
            key,
            expected: None,
        })
        .collect();
    host.store_apply(&gone)?;
    Ok(Outcome::json(json!({ "forgotten": id })))
}

impl Pack for CadStep {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "save" => save(host, request),
            "add" => add(host, request),
            "list" => list(host),
            "open" => open(host, request),
            "draw" => draw(host, request),
            "change" => change(host, request),
            "export" => write(host, request),
            "forget" => forget(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
