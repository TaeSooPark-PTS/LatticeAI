//! Runs real notebooks through the pack, with the real sandbox and the Python of this computer.

mod keeping;
mod libraries;
mod sandbox;
mod verifying;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, Host, Outcome, PackError};
use repro_notebook_pack::ReproNotebook;
use serde_json::{json, Value};

pub type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

/// A notebook file with these cells, as Jupyter writes one.
pub fn notebook(cells: &[&str]) -> Vec<u8> {
    let cells: Vec<Value> = cells
        .iter()
        .map(|source| json!({ "cell_type": "code", "execution_count": null, "metadata": {}, "outputs": [], "source": source }))
        .collect();
    json!({ "cells": cells, "metadata": {}, "nbformat": 4, "nbformat_minor": 5 })
        .to_string()
        .into_bytes()
}

/// A workspace: what the pack kept lives on from one run to the next, the files are given anew.
#[derive(Default)]
pub struct Workspace {
    kept: Vec<(String, Vec<u8>)>,
}

impl Workspace {
    pub fn call(
        &mut self,
        action: &str,
        files: &[(&str, &str, &[u8])],
        wish: Value,
    ) -> Fallible<Result<Outcome, PackError>> {
        let mut host = MemoryHost::for_pack::<ReproNotebook>()?;
        for (slot, name, bytes) in files {
            host = host.file(
                slot,
                name,
                if *slot == "record" {
                    "application/json"
                } else {
                    "application/octet-stream"
                },
                bytes,
            );
        }
        for (key, value) in &self.kept {
            host = host.record(key, value);
        }
        let outcome = host.run::<ReproNotebook>(action, wish);
        self.kept = Host::store_scan(&host, "", None, 100_000)?
            .into_iter()
            .map(|entry| (entry.key, entry.value.0))
            .collect();
        Ok(outcome)
    }

    pub fn run(&mut self, cells: &[&str], data: &[(&str, &[u8])]) -> Fallible<Outcome> {
        self.with("run", cells, data, json!({}))
    }

    pub fn with(
        &mut self,
        action: &str,
        cells: &[&str],
        data: &[(&str, &[u8])],
        wish: Value,
    ) -> Fallible<Outcome> {
        let source = notebook(cells);
        let mut files: Vec<(&str, &str, &[u8])> = vec![("notebook", "분석.ipynb", &source)];
        files.extend(data.iter().map(|(name, bytes)| ("data", *name, *bytes)));
        Ok(self.call(action, &files, wish)??)
    }
}

/// One letter for each cell: ran, cached, failed, not run, stale, waits, same or different.
pub fn letters(outcome: &Outcome) -> String {
    outcome.output["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|cell| cell["status"].as_str()?.chars().next())
        .collect()
}

pub fn file<'a>(outcome: &'a Outcome, name: &str) -> Fallible<&'a [u8]> {
    let file = outcome
        .files
        .iter()
        .find(|file| file.name == name)
        .ok_or_else(|| format!("no file {name}"))?;
    match &file.content {
        Content::Inline(bytes) => Ok(&bytes.0),
        _ => Err("the file is somewhere else".into()),
    }
}

/// Everything that the cells printed or showed as text.
pub fn printed(outcome: &Outcome) -> Fallible<String> {
    let written: Value = serde_json::from_slice(file(outcome, "분석.ipynb")?)?;
    let mut text = String::new();
    for output in written["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|cell| cell["outputs"].as_array().into_iter().flatten())
    {
        for part in [
            &output["text"],
            &output["data"]["text/plain"],
            &output["evalue"],
        ] {
            match part {
                Value::String(part) => text.push_str(part),
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(Value::as_str)
                    .for_each(|part| text.push_str(part)),
                _ => {}
            }
        }
    }
    Ok(text)
}
