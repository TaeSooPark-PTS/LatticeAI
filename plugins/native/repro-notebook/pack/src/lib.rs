//! Runs a Python notebook so that the same data, code and environment always give the same graph of
//! results. Cells run only inside the sandbox of `pack-confine`; when this computer has none,
//! nothing runs. A cell runs again only when something that it read has changed.

mod cache;
mod compare;
mod graph;
mod notebook;
mod python;
mod runner;
mod words;

use std::collections::{BTreeMap, BTreeSet};

use lattice_pack_sdk::{
    input, read_all, Blob, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::cache::Cache;
use crate::graph::Graph;
use crate::notebook::Notebook;
use crate::runner::{Data, Ran, Record, Runner, Setup};
use crate::words::reasons;

const LARGEST_NOTEBOOK: u64 = 128 * 1024 * 1024;
const LARGEST_GRAPH: u64 = 512 * 1024 * 1024;
const LONGEST_ERROR: usize = 2_000;

#[derive(Debug, Default)]
pub struct ReproNotebook;

pub(crate) fn hash(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        text.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        text.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    text
}

fn given<'a>(request: &'a Request, slot: &str) -> PackResult<&'a Blob> {
    request
        .blob(slot)
        .ok_or_else(|| PackError::invalid("a notebook is needed").at(format!("/{slot}")))
}

fn read_notebook(host: &dyn Host, request: &Request) -> PackResult<(String, Notebook)> {
    let blob = given(request, "notebook")?;
    let bytes = read_all(host, blob, LARGEST_NOTEBOOK)?;
    let name = blob
        .name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned();
    Ok((name.clone(), Notebook::read(&name, &bytes)?))
}

fn json_bytes(value: &Value) -> PackResult<Vec<u8>> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|error| PackError::internal(error.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn short(text: &str) -> String {
    text.chars().take(LONGEST_ERROR).collect()
}

fn error_of(record: &Record) -> Value {
    record.error.as_ref().map_or(Value::Null, |error| {
        json!({
            "name": error["name"].as_str().unwrap_or("Error"),
            "message": short(error["message"].as_str().unwrap_or_default()),
            "line": error["line"].as_u64(),
        })
    })
}

fn environment(about: &Value) -> Value {
    json!({
        "hash": about["hash"].as_str().unwrap_or_default(),
        "python": about["python"].as_str().unwrap_or_default(),
        "system": about["system"].as_str().unwrap_or_default(),
        "packages": about["packages"].as_array().map_or(0, Vec::len),
    })
}

fn sandbox() -> PackResult<&'static str> {
    pack_confine::shield()
        .map(|shield| shield.kind)
        .map_err(|error| runner::confined(&error))
}

fn media_type(name: &str) -> &'static str {
    let ending = name
        .rsplit_once('.')
        .map_or("", |(_, ending)| ending)
        .to_ascii_lowercase();
    match ending.as_str() {
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "parquet" => "application/vnd.apache.parquet",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

/// Files of the result with names that differ from each other.
#[derive(Default)]
struct Names(BTreeSet<String>);

impl Names {
    fn free(&mut self, path: &str) -> String {
        let plain = path.replace(['/', '\\'], "_");
        let (stem, ending) = match plain.rsplit_once('.') {
            Some((stem, ending)) if !stem.is_empty() => (stem.to_owned(), format!(".{ending}")),
            _ => (plain.clone(), String::new()),
        };
        let mut name = plain;
        let mut number = 2;
        while !self.0.insert(name.to_lowercase()) {
            name = format!("{stem}-{number}{ending}");
            number += 1;
        }
        name
    }
}

/// Files that the cells left behind, with their hashes.
fn left(records: &[Record]) -> BTreeMap<&str, &runner::Write> {
    let mut files = BTreeMap::new();
    for write in records.iter().flat_map(|record| &record.writes) {
        match write.kind.as_str() {
            "file" => {
                files.insert(write.name.as_str(), write);
            }
            "gone" => {
                files.remove(write.name.as_str());
            }
            _ => {}
        }
    }
    files
}

/// Runs the cells, first with what the cache holds and without it when a part is missing.
fn run_cells(
    host: &dyn Host,
    runner: &mut Runner,
    cache: &mut Cache,
    keep: &str,
    korean: bool,
) -> PackResult<(Value, Vec<Record>)> {
    let kept = runner.next_round()?;
    let plan = runner.plan(host, &cache.all())?;
    let keys: BTreeSet<String> = plan.cells.iter().map(|cell| cell.key.clone()).collect();
    let traces = cache.traces(&keys);
    if plan.cells.iter().any(|cell| cell.status != "cached") {
        cache.unpack(host, &traces, &kept)?;
    }
    let ran = match runner.run(host, &traces, korean)? {
        Ran::All(records) => records,
        Ran::Again => {
            cache.forget(host)?;
            runner.next_round()?;
            match runner.run(host, &BTreeMap::new(), korean)? {
                Ran::All(records) => records,
                Ran::Again => {
                    return Err(PackError::internal(format!(
                        "`{keep}` could not be followed"
                    )))
                }
            }
        }
    };
    Ok((plan.environment, ran))
}

fn run(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let setup: Setup = input(request)?;
    let korean = request.locale.starts_with("ko");
    let seed = setup.seed;
    let (name, notebook) = read_notebook(host, request)?;
    let mut runner = Runner::prepare(host, request, setup, notebook.sources.clone())?;
    let mut cache = Cache::open(host, &name)?;
    let (about, records) = run_cells(host, &mut runner, &mut cache, &name, korean)?;
    let made = |name: &str| runner.made(name);
    let mut files = Vec::new();
    for (path, write) in left(&records) {
        let blob = write.blob.as_deref().unwrap_or_default();
        let bytes = match made(blob) {
            Some(bytes) => Some(bytes),
            None => cache.load(host, blob)?,
        };
        if let Some(bytes) = bytes {
            files.push((path.to_owned(), bytes));
        }
    }
    let used: Vec<(String, Value)> = records
        .iter()
        .filter_map(|record| Some((record.key.clone(), record.trace.clone()?)))
        .collect();
    let saved = cache.save(host, request.now_ms, &used, &made);
    if let Err(error) = &saved {
        host.log(
            lattice_pack_sdk::LogLevel::Warn,
            &format!("results were not kept: {}", error.message),
        );
    }
    let data: Vec<Data> = runner.into_data();
    let graph = Graph::of_run(&records, &notebook.sources, &data, &about, seed);
    let shown: Vec<Option<Vec<Value>>> = records
        .iter()
        .map(|record| (record.status != "not_run").then(|| record.outputs.clone()))
        .collect();
    let mut names = Names::default();
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    let notebook_file = names.free(&format!("{stem}.ipynb"));
    let graph_file = names.free(&format!("{stem}.graph.json"));
    let count = |status: &str| {
        records
            .iter()
            .filter(|record| record.status == status)
            .count()
    };
    let cells: Vec<Value> = records
        .iter()
        .enumerate()
        .map(|(number, record)| {
            json!({
                "cell": number + 1,
                "status": record.status,
                "reasons": reasons(&record.reasons, korean),
                "ms": record.ms,
                "error": error_of(record),
                "watch": record.hints,
                "notes": words::notes(&record.notes, korean),
            })
        })
        .collect();
    let mut listed = Vec::new();
    let mut attached = Vec::new();
    for (path, bytes) in files {
        let file = names.free(&path);
        listed.push(
            json!({ "path": path, "file": file, "bytes": bytes.len(), "sha256": hash(&bytes) }),
        );
        attached.push((file, bytes));
    }
    let mut outcome = Outcome::json(json!({
        "run": graph.root,
        "cells": cells,
        "ran": count("ran"),
        "cached": count("cached"),
        "failed": count("failed"),
        "not_run": count("not_run"),
        "environment": environment(&about),
        "sandbox": sandbox()?,
        "notebook": &notebook_file,
        "graph": &graph_file,
        "files": listed,
    }))
    .with_file(
        &notebook_file,
        "application/x-ipynb+json",
        notebook.with_outputs(&shown, &graph.root)?,
    )
    .with_file(
        &graph_file,
        "application/json",
        json_bytes(&graph.to_json())?,
    );
    for (file, bytes) in attached {
        let kind = media_type(&file);
        outcome = outcome.with_file(&file, kind, bytes);
    }
    Ok(outcome)
}

fn plan(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let setup: Setup = input(request)?;
    let korean = request.locale.starts_with("ko");
    let (name, notebook) = read_notebook(host, request)?;
    let mut runner = Runner::prepare(host, request, setup, notebook.sources)?;
    let cache = Cache::open(host, &name)?;
    runner.next_round()?;
    let plan = runner.plan(host, &cache.all())?;
    let cells: Vec<Value> = plan
        .cells
        .iter()
        .enumerate()
        .map(|(number, cell)| {
            json!({
                "cell": number + 1,
                "status": cell.status,
                "reasons": reasons(&cell.reasons, korean),
                "uses": cell.uses,
                "sets": cell.sets,
                "watch": cell.hints,
                "problem": cell.problem.as_ref().map(|(name, message)| short(&format!("{name}: {message}"))),
            })
        })
        .collect();
    let count = |status: &str| {
        plan.cells
            .iter()
            .filter(|cell| cell.status == status)
            .count()
    };
    Ok(Outcome::json(json!({
        "cells": cells,
        "cached": count("cached"),
        "to_run": count("stale"),
        "depends": count("waits"),
        "environment": environment(&plan.environment),
    })))
}

/// One run that uses nothing from the cache.
fn fresh(host: &dyn Host, runner: &mut Runner, korean: bool) -> PackResult<(Value, Vec<Record>)> {
    runner.next_round()?;
    let about = runner.plan(host, &BTreeMap::new())?.environment;
    match runner.run(host, &BTreeMap::new(), korean)? {
        Ran::All(records) => Ok((about, records)),
        Ran::Again => Err(PackError::internal("the cells could not be followed")),
    }
}

fn verify(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let setup: Setup = input(request)?;
    let korean = request.locale.starts_with("ko");
    let seed = setup.seed;
    let (name, notebook) = read_notebook(host, request)?;
    let record = match request.blob("record") {
        Some(blob) => {
            let bytes = read_all(host, blob, LARGEST_GRAPH)?;
            let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            let read = Graph::read(&value).ok_or_else(|| {
                PackError::invalid("this is no graph of an earlier run").at("/record")
            })?;
            Some(read)
        }
        None => None,
    };
    let mut runner = Runner::prepare(host, request, setup, notebook.sources.clone())?;
    let (about, first) = fresh(host, &mut runner, korean)?;
    let second = match record {
        Some(_) => None,
        None => Some(fresh(host, &mut runner, korean)?.1),
    };
    let data: Vec<Data> = runner
        .data()
        .map(|data| Data {
            name: data.name.clone(),
            sha256: data.sha256.clone(),
            bytes: data.bytes,
        })
        .collect();
    let now = Graph::of_run(&first, &notebook.sources, &data, &about, seed);
    let (other, intact) = match (record, second) {
        (Some(read), _) => read,
        (None, Some(second)) => (
            Graph::of_run(&second, &notebook.sources, &data, &about, seed),
            true,
        ),
        (None, None) => return Err(PackError::internal("nothing to compare with")),
    };
    let from_record = request.blob("record").is_some();
    let found = compare::compare(&now, &other, &first, &notebook.saved);
    let graph_file = format!(
        "{}.graph.json",
        name.rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem)
    );
    let failed = first
        .iter()
        .filter(|record| record.status == "failed")
        .count();
    let same =
        found.cells.iter().all(|cell| cell["status"] != "different") && found.same_shape && intact;
    Ok(Outcome::json(json!({
        "same": same,
        "run": now.root,
        "other_run": other.root,
        "against": if from_record { "record" } else { "second_run" },
        "record_intact": intact,
        "cells": found.cells,
        "different": found.cells.iter().filter(|cell| cell["status"] == "different").count(),
        "failed": failed,
        "saved_outputs_differ": found.saved_differ,
        "changed_data": found.data,
        "changed_packages": found.packages,
        "environment": environment(&about),
        "sandbox": sandbox()?,
        "graph": &graph_file,
    }))
    .with_file(&graph_file, "application/json", json_bytes(&now.to_json())?))
}

impl Pack for ReproNotebook {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "run" => run(host, request),
            "plan" => plan(host, request),
            "verify" => verify(host, request),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
