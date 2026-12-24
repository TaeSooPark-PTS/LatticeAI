//! The graph of a run. Every node is named by the hash of its own content and of the nodes it
//! rests on, so the name of the run stands for its data, code, environment and results together.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::hash;
use crate::runner::{Data, Record};

pub const SCHEMA: &str = "lattice.repro-graph.v1";

#[derive(Default)]
pub struct Graph {
    nodes: BTreeMap<String, Value>,
    pub root: String,
}

/// JSON with sorted names and no spaces, the same on every computer.
fn canonical(value: &Value, to: &mut String) {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            to.push('{');
            for (number, (name, value)) in sorted.into_iter().enumerate() {
                if number > 0 {
                    to.push(',');
                }
                to.push_str(&Value::from(name.as_str()).to_string());
                to.push(':');
                canonical(value, to);
            }
            to.push('}');
        }
        Value::Array(items) => {
            to.push('[');
            for (number, value) in items.iter().enumerate() {
                if number > 0 {
                    to.push(',');
                }
                canonical(value, to);
            }
            to.push(']');
        }
        other => to.push_str(&other.to_string()),
    }
}

pub fn name_of(value: &Value) -> String {
    let mut text = String::new();
    canonical(value, &mut text);
    hash(text.as_bytes())
}

impl Graph {
    fn add(&mut self, kind: &str, content: &Value) -> String {
        let node = json!({ "kind": kind, "content": content });
        let id = name_of(&node);
        self.nodes.insert(id.clone(), node);
        id
    }

    pub fn of_run(
        records: &[Record],
        sources: &[String],
        data: &[Data],
        environment: &Value,
        seed: u64,
    ) -> Self {
        let mut graph = Self::default();
        let mut about = environment.clone();
        if let Some(about) = about.as_object_mut() {
            about.remove("hash");
        }
        let environment = graph.add("environment", &about);
        let mut made_by: BTreeMap<&str, String> = BTreeMap::new();
        let mut inputs = Vec::new();
        for file in data {
            let id = graph.add(
                "data",
                &json!({ "name": file.name, "sha256": file.sha256, "bytes": file.bytes }),
            );
            made_by.insert(&file.name, id.clone());
            inputs.push(id);
        }
        let mut cells = Vec::new();
        for (record, source) in records.iter().zip(sources) {
            let code = graph.add("code", &json!({ "source": source }));
            if record.status == "not_run" {
                cells.push(json!({ "code": code, "execution": null }));
                continue;
            }
            let reads: BTreeSet<String> = record
                .reads
                .iter()
                .filter_map(|read| made_by.get(read.name.as_str()).cloned())
                .collect();
            let mut results = Vec::new();
            for write in &record.writes {
                if write.kind == "gone" {
                    made_by.remove(write.name.as_str());
                    results.push(json!({ "name": write.name, "gone": true }));
                    continue;
                }
                let id = graph.add(
                    "value",
                    &json!({ "name": write.name, "type": write.kind, "hash": write.hash }),
                );
                results.push(json!({ "name": write.name, "value": id }));
                made_by.insert(&write.name, id);
            }
            let shown = graph.add("output", &json!({ "outputs": record.outputs }));
            let execution = graph.add(
                "execution",
                &json!({
                    "code": code,
                    "environment": environment,
                    "reads": reads,
                    "results": results,
                    "output": shown,
                    "failed": record.error.is_some(),
                    "seed": record.chance.then_some(seed),
                }),
            );
            cells.push(json!({ "code": code, "execution": execution }));
        }
        graph.root = graph.add(
            "run",
            &json!({ "environment": environment, "data": inputs, "cells": cells, "seed": seed }),
        );
        graph
    }

    pub fn to_json(&self) -> Value {
        json!({ "schema": SCHEMA, "root": self.root, "nodes": self.nodes })
    }

    /// Reads a graph file and checks that every node still has the content that its name stands for.
    pub fn read(value: &Value) -> Option<(Self, bool)> {
        if value["schema"] != SCHEMA {
            return None;
        }
        let root = value["root"].as_str()?.to_owned();
        let nodes: BTreeMap<String, Value> = value["nodes"]
            .as_object()?
            .iter()
            .map(|(id, node)| (id.clone(), node.clone()))
            .collect();
        let intact =
            nodes.iter().all(|(id, node)| name_of(node) == *id) && nodes.contains_key(&root);
        let graph = Self { nodes, root };
        let whole = intact && graph.rests_on_itself();
        Some((graph, whole))
    }

    fn rests_on_itself(&self) -> bool {
        let run = self.node(&self.root);
        let known = |id: &Value| id.as_str().is_some_and(|id| self.nodes.contains_key(id));
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        known(&run["environment"])
            && list(&run["data"]).iter().all(known)
            && list(&run["cells"]).iter().all(|cell| {
                let execution = &cell["execution"];
                known(&cell["code"])
                    && (execution.is_null()
                        || (known(execution) && {
                            let execution = self.node(execution.as_str().unwrap_or_default());
                            known(&execution["output"])
                                && list(&execution["reads"]).iter().all(known)
                                && list(&execution["results"])
                                    .iter()
                                    .all(|result| result["gone"] == true || known(&result["value"]))
                        }))
            })
    }

    /// The content of a node, or null.
    pub fn node(&self, id: &str) -> &Value {
        self.nodes
            .get(id)
            .map_or(&Value::Null, |node| &node["content"])
    }

    pub fn linked(&self, id: &Value) -> &Value {
        self.node(id.as_str().unwrap_or_default())
    }

    pub fn run(&self) -> &Value {
        self.node(&self.root)
    }

    /// What a cell left behind: each name with the hash of its value.
    pub fn results(&self, execution: &Value) -> BTreeMap<String, String> {
        execution["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|result| {
                let hash = self.linked(&result["value"])["hash"]
                    .as_str()
                    .unwrap_or("-");
                Some((result["name"].as_str()?.to_owned(), hash.to_owned()))
            })
            .collect()
    }
}
