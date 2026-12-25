//! Collects texts that the owner approved, one by one, and makes versions of them to learn from.

use lattice_pack_sdk::{
    export_pack, input, read_all, Bytes, ErrorCode, Host, Outcome, Pack, PackError, PackResult,
    Request, StoreEntry, StoreOp, TrustLabel,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use training_dataset::{
    build, difference, leaked, may_learn, sha256, verify, Approval, Origin, Plan, Record, Rights,
    Source,
};

const MOST_TEXT: u64 = 8 * 1024 * 1024;
const MOST_FILE: u64 = 64 * 1024 * 1024;
const PAGE: u32 = 200;
/// Messages of one conversation that are read.
const MOST_MESSAGES: u32 = 500;
const SAMPLES: &str = "samples.jsonl";
const RECORD: &str = "record.json";

/// The pack.
#[derive(Debug, Default)]
pub struct TrainingDataset;

export_pack!(TrainingDataset);

#[derive(Deserialize)]
struct ApproveInput {
    id: String,
    rights: Rights,
    #[serde(default)]
    derived_from: Vec<String>,
}

#[derive(Deserialize)]
struct WithdrawInput {
    id: String,
}

#[derive(Deserialize)]
struct SnapshotInput {
    name: String,
    #[serde(default = "usual_markers")]
    markers: usize,
    #[serde(default = "usual_length")]
    longest: usize,
}

fn usual_markers() -> usize {
    8
}

fn usual_length() -> usize {
    1_200
}

#[derive(Deserialize)]
struct CompareInput {
    name: String,
    old: u32,
    new: u32,
}

#[derive(Deserialize)]
struct NameInput {
    name: String,
}

#[derive(Serialize)]
struct Approved<'a> {
    id: &'a str,
    title: &'a str,
    kind: &'a str,
    rights: Option<&'a Rights>,
    approved_at_ms: u64,
}

/// A text as the application has it now.
struct Current {
    kind: String,
    title: String,
    text: String,
    label: TrustLabel,
}

fn approved_key(id: &str) -> String {
    format!("approved/{id}")
}

fn record_key(name: &str, version: u32) -> String {
    format!("record/{name}/{version:08}")
}

fn parsed<T: DeserializeOwned>(bytes: &[u8], what: &str) -> PackResult<T> {
    serde_json::from_slice(bytes).map_err(|error| PackError::invalid(format!("{what}: {error}")))
}

fn blocked(error: &training_dataset::Refusal) -> PackError {
    PackError::denied(error.to_string())
}

/// The text of a document or message, and its label. A message without stored text has a summary.
fn single(host: &dyn Host, id: &str, summary: &str) -> PackResult<Option<(String, TrustLabel)>> {
    match host.document_open(id, "text") {
        Ok(blob) => {
            let bytes = read_all(host, &blob, MOST_TEXT)?;
            let text = String::from_utf8(bytes)
                .map_err(|_| PackError::invalid(format!("`{id}` is not text")))?;
            Ok(Some((text, blob.label)))
        }
        Err(error) if error.code == ErrorCode::NotFound => {
            let node = host.graph_node(id)?;
            Ok((!summary.trim().is_empty()).then(|| (summary.to_owned(), node.label)))
        }
        Err(error) => Err(error),
    }
}

/// Reads a document, or all messages of a conversation in their order.
fn current(host: &dyn Host, id: &str) -> PackResult<Current> {
    let node = host.graph_node(id)?;
    let mut label = node.label.clone();
    let mut parts = Vec::new();
    if matches!(node.kind.as_str(), "Chat" | "Conversation") {
        let around = host.graph_neighbors(id, &[], MOST_MESSAGES)?;
        let mut messages: Vec<_> = around
            .nodes
            .into_iter()
            .filter(|one| matches!(one.kind.as_str(), "Message" | "AIResponse"))
            .collect();
        let time = |properties: &serde_json::Value| {
            ["created_at", "timestamp", "ts"]
                .iter()
                .find_map(|key| properties[*key].as_str().map(str::to_owned))
                .unwrap_or_default()
        };
        messages.sort_by_cached_key(|one| (time(&one.properties), one.id.clone()));
        for message in messages {
            if let Some((text, own)) = single(host, &message.id, &message.summary)? {
                label = label.join(&own).join(&message.label);
                parts.push(text);
            }
        }
    }
    if parts.is_empty() {
        if let Some((text, own)) = single(host, id, &node.summary)? {
            label = label.join(&own);
            parts.push(text);
        }
    }
    let text = parts.join("\n\n");
    if text.trim().is_empty() {
        return Err(PackError::new(
            ErrorCode::NotFound,
            format!("`{id}` has no text"),
        ));
    }
    Ok(Current {
        kind: node.kind,
        title: node.title,
        text,
        label,
    })
}

fn approve(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: ApproveInput = input(request)?;
    let now = current(host, &input.id)?;
    if !may_learn(&now.label) {
        return Err(PackError::denied("a secret is never learned from").at("/id"));
    }
    let sum = sha256(now.text.as_bytes());
    let origin = Origin {
        kind: now.kind,
        title: now.title,
        sha256: sum.clone(),
        label: Some(now.label),
        rights: Some(input.rights),
        approval: Some(Approval {
            at_ms: request.now_ms,
            sha256: sum.clone(),
        }),
        derived_from: input.derived_from,
        id: input.id,
    };
    host.store_apply(&[StoreOp::Put {
        key: approved_key(&origin.id),
        value: Bytes(serde_json::to_vec(&origin)?),
        expected: None,
    }])?;
    Ok(Outcome::json(json!({
        "id": origin.id,
        "characters": now.text.chars().count(),
        "sha256": sum,
        "label": origin.label,
    })))
}

fn withdraw(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: WithdrawInput = input(request)?;
    let key = approved_key(&input.id);
    if host.store_get(&key)?.is_none() {
        return Err(PackError::new(ErrorCode::NotFound, "this text is not approved").at("/id"));
    }
    host.store_apply(&[StoreOp::Delete {
        key,
        expected: None,
    }])?;
    let affected: Vec<_> = records(host, "record/")?
        .into_iter()
        .filter(|record| record.sources.iter().any(|source| source.id == input.id))
        .map(|record| json!({"name": record.name, "version": record.version}))
        .collect();
    Ok(Outcome::json(json!({"id": input.id, "still_in": affected})))
}

fn entries(host: &dyn Host, prefix: &str) -> PackResult<Vec<StoreEntry>> {
    let mut all: Vec<StoreEntry> = Vec::new();
    loop {
        let after = all.last().map(|entry| entry.key.clone());
        let page = host.store_scan(prefix, after.as_deref(), PAGE)?;
        if page.is_empty() {
            return Ok(all);
        }
        all.extend(page);
    }
}

fn origins(host: &dyn Host) -> PackResult<Vec<Origin>> {
    entries(host, "approved/")?
        .iter()
        .map(|entry| parsed(&entry.value.0, &entry.key))
        .collect()
}

fn records(host: &dyn Host, prefix: &str) -> PackResult<Vec<Record>> {
    entries(host, prefix)?
        .iter()
        .map(|entry| parsed(&entry.value.0, &entry.key))
        .collect()
}

fn approved(host: &dyn Host) -> PackResult<Outcome> {
    let origins = origins(host)?;
    let shown: Vec<_> = origins
        .iter()
        .map(|origin| Approved {
            id: &origin.id,
            title: &origin.title,
            kind: &origin.kind,
            rights: origin.rights.as_ref(),
            approved_at_ms: origin
                .approval
                .as_ref()
                .map_or(0, |approval| approval.at_ms),
        })
        .collect();
    Ok(Outcome::json(json!({"approved": shown})))
}

fn check_name(name: &str) -> PackResult<()> {
    let valid = |letter: char| letter.is_alphanumeric() || matches!(letter, ' ' | '-' | '_');
    if name.trim().is_empty() || !name.chars().all(valid) {
        return Err(
            PackError::invalid("a name has letters, digits, spaces, `-` and `_`").at("/name"),
        );
    }
    Ok(())
}

fn snapshot(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: SnapshotInput = input(request)?;
    check_name(&input.name)?;
    let origins = origins(host)?;
    let mut sources = Vec::with_capacity(origins.len());
    for (at, mut origin) in origins.into_iter().enumerate() {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        host.progress((at * 900 / 1.max(sources.capacity())) as u32, &origin.title);
        let now = match current(host, &origin.id) {
            Ok(now) => now,
            Err(error) if error.code == ErrorCode::NotFound => {
                let id = origin.id.escape_debug();
                return Err(PackError::denied(format!(
                    "blocked: `{id}` is gone, so its origin cannot be shown"
                )));
            }
            Err(error) => return Err(error),
        };
        origin.sha256 = sha256(now.text.as_bytes());
        // WHY: a text can become stricter after its approval, and never laxer than it was then.
        origin.label = origin.label.map(|label| label.join(&now.label));
        sources.push(Source {
            origin,
            text: now.text,
        });
    }
    let previous = records(host, &format!("record/{}/", input.name))?.pop();
    let plan = Plan {
        name: &input.name,
        created_at_ms: request.now_ms,
        previous: previous.as_ref(),
        seed: &request.seed.to_le_bytes(),
        canaries: input.markers,
        longest: input.longest,
    };
    let (record, samples) = build(&plan, &sources).map_err(|error| blocked(&error))?;
    let text = serde_json::to_vec_pretty(&record)?;
    host.store_apply(&[StoreOp::Put {
        key: record_key(&record.name, record.version),
        value: Bytes(serde_json::to_vec(&record)?),
        expected: Some(0),
    }])?;
    Ok(Outcome::json(json!({
        "name": record.name,
        "version": record.version,
        "sources": record.sources.len(),
        "samples": record.samples.len(),
        "markers": record.canaries.len(),
        "label": record.label,
        "sha256": record.samples_sha256,
    }))
    .with_file(SAMPLES, "application/jsonl", samples.into_bytes())
    .with_file(RECORD, "application/json", text))
}

fn versions(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: NameInput = input(request)?;
    check_name(&input.name)?;
    let records = records(host, &format!("record/{}/", input.name))?;
    let mut before = None;
    let mut shown = Vec::with_capacity(records.len());
    for record in &records {
        let unbroken = record.previous == before;
        shown.push(json!({
            "version": record.version,
            "created_at_ms": record.created_at_ms,
            "sources": record.sources.len(),
            "samples": record.samples.len(),
            "unbroken": unbroken,
        }));
        before = Some(record.checksum().map_err(|error| blocked(&error))?);
    }
    Ok(Outcome::json(json!({"versions": shown})))
}

fn compare(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: CompareInput = input(request)?;
    check_name(&input.name)?;
    let find = |version: u32, field: &str| -> PackResult<Record> {
        let entry = host.store_get(&record_key(&input.name, version))?;
        let entry = entry.ok_or_else(|| {
            PackError::new(
                ErrorCode::NotFound,
                format!("there is no version {version}"),
            )
            .at(field)
        })?;
        parsed(&entry.value.0, &entry.key)
    };
    Outcome::of(&difference(
        &find(input.old, "/old")?,
        &find(input.new, "/new")?,
    ))
}

fn file(host: &dyn Host, request: &Request, slot: &str) -> PackResult<String> {
    let place = format!("/inputs/{slot}");
    let blob = request
        .blob(slot)
        .ok_or_else(|| PackError::invalid("a file is missing").at(&place))?;
    String::from_utf8(read_all(host, blob, MOST_FILE)?)
        .map_err(|_| PackError::invalid("this file is not text").at(place))
}

fn check(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let record: Record = parsed(file(host, request, "record")?.as_bytes(), "record")?;
    let samples = verify(&record, &file(host, request, "samples")?);
    let samples = samples.map_err(|error| blocked(&error))?;
    Ok(Outcome::json(json!({
        "name": record.name,
        "version": record.version,
        "samples": samples.len(),
        "label": record.label,
        "rights": record.rights(),
    })))
}

fn leaks(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let record: Record = parsed(file(host, request, "record")?.as_bytes(), "record")?;
    let answers = file(host, request, "answers")?;
    let found: Vec<&str> = leaked(&record.canaries, &answers)
        .iter()
        .map(|canary| canary.sample.as_str())
        .collect();
    Ok(Outcome::json(json!({
        "markers": record.canaries.len(),
        "found": found,
        "safe": found.is_empty() && !record.canaries.is_empty(),
    })))
}

impl Pack for TrainingDataset {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "approve" => approve(host, request),
            "withdraw" => withdraw(host, request),
            "approved" => approved(host),
            "snapshot" => snapshot(host, request),
            "versions" => versions(host, request),
            "compare" => compare(host, request),
            "check" => check(host, request),
            "leaks" => leaks(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

#[cfg(test)]
mod tests;
