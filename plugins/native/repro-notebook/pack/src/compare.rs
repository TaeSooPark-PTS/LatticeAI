//! Compares two runs of the same notebook, cell by cell, and says what may have made them differ.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::graph::Graph;
use crate::notebook::joined;
use crate::runner::Record;

pub struct Found {
    pub cells: Vec<Value>,
    pub same_shape: bool,
    pub saved_differ: usize,
    pub data: Vec<String>,
    pub packages: Vec<Value>,
}

/// The words that a cell shows, without addresses and without pictures, which depend on the
/// version of the library that draws them.
fn words(outputs: &[Value]) -> String {
    let mut text = String::new();
    for output in outputs {
        match output["output_type"].as_str() {
            Some("stream") if output["name"] == "stdout" => {
                text.push_str(&joined(output.get("text")))
            }
            Some("execute_result" | "display_data") => {
                text.push_str(&joined(output["data"].get("text/plain")));
                text.push('\n');
            }
            Some("error") => {
                text.push_str(output["ename"].as_str().unwrap_or_default());
                text.push('\n');
            }
            _ => {}
        }
    }
    let mut plain = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("0x") {
        plain.push_str(&rest[..at]);
        plain.push_str("0x");
        rest = rest[at + 2..].trim_start_matches(|letter: char| letter.is_ascii_hexdigit());
    }
    plain.push_str(rest);
    plain
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn data_of(graph: &Graph) -> BTreeMap<String, String> {
    graph.run()["data"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| graph.linked(id))
        .filter_map(|file| {
            Some((
                file["name"].as_str()?.to_owned(),
                file["sha256"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

fn packages_of(environment: &Value) -> BTreeMap<String, String> {
    let mut found: BTreeMap<String, String> = environment["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|pair| Some((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned())))
        .collect();
    for name in ["python", "system", "processor"] {
        found.insert(
            name.to_owned(),
            environment[name].as_str().unwrap_or_default().to_owned(),
        );
    }
    found
}

/// Names whose content differs, with the content on both sides.
fn differing<'a>(
    before: &'a BTreeMap<String, String>,
    now: &'a BTreeMap<String, String>,
) -> Vec<(&'a String, Option<&'a String>, Option<&'a String>)> {
    let names: BTreeSet<&String> = before.keys().chain(now.keys()).collect();
    names
        .into_iter()
        .map(|name| (name, before.get(name), now.get(name)))
        .filter(|(_, before, now)| before != now)
        .collect()
}

pub fn compare(
    now: &Graph,
    other: &Graph,
    records: &[Record],
    saved: &[Option<Vec<Value>>],
) -> Found {
    let list = |graph: &Graph| graph.run()["cells"].as_array().cloned().unwrap_or_default();
    let (own, others) = (list(now), list(other));
    let (data_before, data_now) = (data_of(other), data_of(now));
    let data: Vec<String> = differing(&data_before, &data_now)
        .into_iter()
        .map(|(name, ..)| name.clone())
        .collect();
    let packages_before = packages_of(other.linked(&other.run()["environment"]));
    let packages_now = packages_of(now.linked(&now.run()["environment"]));
    let packages: Vec<Value> = differing(&packages_before, &packages_now)
        .into_iter()
        .map(|(name, before, now)| json!({ "name": name, "before": before, "now": now }))
        .collect();
    let mut writer: BTreeMap<&str, usize> = BTreeMap::new();
    let mut spoiled: BTreeSet<usize> = BTreeSet::new();
    let mut cells = Vec::new();
    let mut saved_differ = 0;
    for (number, record) in records.iter().enumerate() {
        let (cell, earlier) = (&own[number], others.get(number).unwrap_or(&Value::Null));
        let (execution, before) = (
            now.linked(&cell["execution"]),
            other.linked(&earlier["execution"]),
        );
        let mut differs: Vec<String> = Vec::new();
        if execution.is_null() != before.is_null() || execution["failed"] != before["failed"] {
            differs.push("status".to_owned());
        } else if !execution.is_null() {
            if now.linked(&execution["output"]) != other.linked(&before["output"]) {
                differs.push("output".to_owned());
            }
            let (left, right) = (other.results(before), now.results(execution));
            differs.extend(
                differing(&left, &right)
                    .into_iter()
                    .map(|(name, ..)| format!("value:{name}")),
            );
        }
        let mut causes: BTreeSet<&str> = BTreeSet::new();
        let differs_here = !differs.is_empty();
        if differs_here {
            if cell["code"] != earlier["code"] {
                causes.insert("code");
            }
            causes.extend(record.hints.iter().map(String::as_str));
            for read in &record.reads {
                if data.contains(&read.name) {
                    causes.insert("data");
                }
                let Some(from) = writer.get(read.name.as_str()) else {
                    continue;
                };
                if spoiled.contains(from) {
                    causes.insert("upstream");
                }
                let kinds = &records[*from].writes;
                if kinds.iter().any(|write| {
                    write.name == read.name && matches!(write.kind.as_str(), "function" | "class")
                }) {
                    causes.extend(records[*from].hints.iter().map(String::as_str));
                }
            }
            if !packages.is_empty() {
                causes.insert("environment");
            }
            if causes.is_empty() {
                causes.insert("unknown");
            }
            spoiled.insert(number);
        }
        for write in &record.writes {
            writer.insert(&write.name, number);
        }
        let as_saved = saved
            .get(number)
            .and_then(Option::as_ref)
            .filter(|_| record.status != "not_run")
            .map(|saved| words(saved) == words(&record.outputs));
        saved_differ += usize::from(as_saved == Some(false));
        let status = match record.status.as_str() {
            _ if differs_here => "different",
            "not_run" => "not_run",
            _ => "same",
        };
        cells.push(json!({
            "cell": number + 1,
            "status": status,
            "differs": differs,
            "causes": causes,
            "watch": record.hints,
            "as_saved": as_saved,
            "error": crate::error_of(record),
        }));
    }
    Found {
        cells,
        same_shape: own.len() == others.len(),
        saved_differ,
        data,
        packages,
    }
}
