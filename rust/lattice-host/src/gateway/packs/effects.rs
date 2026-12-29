//! What packs suggest: how it waits for the owner, and what happens once they approve it.

use lattice_platform_agent::governance::review_workspace::ReviewWorkspace;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lattice_agent::tools::native_readonly::DOCUMENT_MAX_READ_BYTES;
use lattice_agent::tools::safe_io::safe_read_bytes;
use lattice_agent::tools::sandbox::Workspace;
use lattice_auth::governance::proposals::MAX_STAGED_BYTES;
use lattice_base::runtime::sha256_bytes;
use lattice_base::store::{CoreError, Store};
use lattice_graph_store::graph_write::canvas::BoardSave;
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_ingest_pipeline::parse::{change_workbook, ChangedWorkbook, SheetChange};
use lattice_packs::runs::{Finished, SavedFile};
use lattice_platform::review_queue::ReviewEffects;
use lattice_plugin_api::types::{EffectRequest, PackError, PackResult, Proposal, ProposalTarget};
use lattice_retrieval::search_api::RetrievalApiState;
use lattice_search::graph_reads::{traverse, TraverseOptions};
use lattice_store_api::graph::NodeSpec;
use lattice_store_api::mutation::{GraphWritePort, MutationBatch};
use serde_json::{json, Map, Value};

use super::services::{visible, AppServices};

/// People cannot add entries with this source over HTTP.
const SOURCE: &str = "pack";
const PROPOSAL: &str = "pack_proposal";
const EFFECT: &str = "pack_effect";
const CELLS: &str = "cell-patch";
/// Where the board format of the canvas is defined for the screen.
const BOARD_SCHEMA: &str = "lattice.canvas.v1";
/// Packs place nodes for a drawing with small boxes. Cards of the canvas are larger.
const CARD_SPREAD: (f64, f64) = (1.5, 1.4);
const MOST_CARDS: usize = 500;
const MOST_DIFF_LINES: usize = 400;
const MOST_FILE: usize = 4 * 1024 * 1024;

/// One entry for the review queue.
pub struct Item {
    pub title: String,
    pub summary: String,
    pub source: &'static str,
    pub kind: &'static str,
    pub payload: Value,
}

/// The entries for everything that a finished run suggests.
pub fn items(result: &Finished, folder: &Path) -> PackResult<Vec<Item>> {
    let proposals = result
        .proposals
        .iter()
        .map(|proposal| proposed(proposal, &result.files, folder));
    let effects = result.effects.iter().map(asked);
    proposals.chain(effects).collect()
}

fn asked(effect: &EffectRequest) -> PackResult<Item> {
    Ok(Item {
        title: effect.summary.clone(),
        summary: effect.summary.clone(),
        source: SOURCE,
        kind: EFFECT,
        payload: serde_json::to_value(effect)?,
    })
}

fn proposed(proposal: &Proposal, files: &[SavedFile], folder: &Path) -> PackResult<Item> {
    let mut payload = serde_json::to_value(proposal)?;
    if let ProposalTarget::Document { document_id, .. } = &proposal.target {
        if proposal.format == CELLS {
            let (known, changed) =
                changed_sheet(folder, document_id, &proposal.patch).map_err(PackError::invalid)?;
            payload["path"] = json!(document_id);
            payload["base_sha256"] = json!(sha256_bytes(&known));
            payload["diff"] = changed.diff.into_iter().take(MOST_DIFF_LINES).collect();
        }
    }
    if let ProposalTarget::NewFile(path) = &proposal.target {
        let bytes = content(proposal, files)?;
        match String::from_utf8(bytes) {
            Ok(text) if text.len() <= MAX_STAGED_BYTES => {
                return Ok(new_text(path, &text, &proposal.summary));
            }
            Ok(text) => payload["content"] = json!(STANDARD.encode(text)),
            Err(error) => payload["content"] = json!(STANDARD.encode(error.as_bytes())),
        }
    }
    Ok(Item {
        title: proposal.summary.clone(),
        summary: proposal.summary.clone(),
        source: SOURCE,
        kind: PROPOSAL,
        payload,
    })
}

fn content(proposal: &Proposal, files: &[SavedFile]) -> PackResult<Vec<u8>> {
    let name = proposal.patch["file"].as_str().unwrap_or_default();
    let file = files
        .iter()
        .find(|file| file.name == name)
        .ok_or_else(|| PackError::internal(format!("the proposed file `{name}` is missing")))?;
    if file.size > MOST_FILE as u64 {
        return Err(PackError::invalid("a proposed file may have up to 4 MiB"));
    }
    std::fs::read(&file.path).map_err(|error| PackError::internal(error.to_string()))
}

/// A new text file is a change proposal like those of the agent. It never replaces a file.
fn new_text(path: &str, text: &str, summary: &str) -> Item {
    let lines = text.lines().count();
    let head = [
        "--- /dev/null".to_owned(),
        format!("+++ b/{path}"),
        format!("@@ -0,0 +1,{lines} @@"),
    ];
    let diff: Vec<String> = head
        .into_iter()
        .chain(text.lines().map(|line| format!("+{line}")))
        .take(MOST_DIFF_LINES)
        .collect();
    Item {
        title: format!("{summary}: {path}"),
        summary: summary.to_owned(),
        source: "change_proposal",
        kind: "file_update",
        payload: json!({
            "path": path,
            "tier": if diff.len() <= 40 { "small" } else { "large" },
            "diff": diff,
            "new_content": text,
            "before_bytes": 0,
            "after_bytes": text.len(),
            "base_exists": false,
            "base_sha256": "",
        }),
    }
}

/// Carries out what packs suggested and a person approved.
pub struct PackEffects {
    store: Arc<Store>,
    retrieval: Arc<RetrievalApiState>,
    folders: ReviewWorkspace,
}

fn told(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// A workbook of the agent folder as it is, and with the cells that a pack drafted.
fn changed_sheet(
    folder: &Path,
    path: &str,
    patch: &Value,
) -> Result<(Vec<u8>, ChangedWorkbook), String> {
    let workspace = Workspace::new(folder).map_err(told)?;
    let place = workspace.resolve(path).map_err(|error| error.message)?;
    if !place.is_file() {
        return Err(format!("there is no workbook `{path}` in the agent folder"));
    }
    let known = safe_read_bytes(&workspace, &place, DOCUMENT_MAX_READ_BYTES)
        .map_err(|error| error.message)?;
    let changes: Vec<SheetChange> = match patch {
        Value::Array(_) => serde_json::from_value(patch.clone()),
        one => serde_json::from_value(one.clone()).map(|one| vec![one]),
    }
    .map_err(told)?;
    let changed = change_workbook(path, &known, &changes).map_err(told)?;
    Ok((known, changed))
}

fn short_id(item: &Value) -> String {
    let id = item["id"].as_str().unwrap_or_default();
    lattice_base::runtime::sha256_bytes(id.as_bytes())
        .chars()
        .take(24)
        .collect()
}

impl PackEffects {
    pub fn new(services: &AppServices) -> Self {
        Self {
            store: Arc::clone(&services.store),
            retrieval: Arc::clone(&services.retrieval),
            folders: ReviewWorkspace::new(&services.governance),
        }
    }

    /// Writes a file that is not text. A file that is there already stays as it is.
    fn write_new(folder: &Workspace, path: &str, payload: &Value) -> Result<Value, String> {
        let content = payload["content"].as_str().unwrap_or_default();
        let bytes = STANDARD.decode(content).map_err(told)?;
        let place = folder.resolve(path).map_err(|error| error.message)?;
        if safe_read_bytes(folder, &place, bytes.len() as u64).is_ok_and(|known| known == bytes) {
            return Ok(json!({"path": path}));
        }
        if place.exists() {
            return Err(format!("`{path}` exists already"));
        }
        let folder = place.parent().ok_or("a file needs a folder")?;
        std::fs::create_dir_all(folder).map_err(told)?;
        let mut half = tempfile::NamedTempFile::new_in(folder).map_err(told)?;
        std::io::Write::write_all(&mut half, &bytes).map_err(told)?;
        half.persist_noclobber(&place).map_err(told)?;
        Ok(json!({"path": path}))
    }

    /// Writes the reviewed cells into the workbook that was reviewed.
    fn write_cells(folder: &Workspace, payload: &Value) -> Result<Value, String> {
        let path = payload["path"].as_str().unwrap_or_default();
        let (known, changed) = changed_sheet(folder.root(), path, &payload["patch"])?;
        if payload["base_sha256"] != sha256_bytes(&known) {
            return Err(format!("`{path}` changed after this was suggested"));
        }
        let place = folder.resolve(path).map_err(|error| error.message)?;
        lattice_auth::atomic::replace_bytes(&place, &changed.bytes).map_err(told)?;
        Ok(json!({"path": path}))
    }

    /// Puts nodes of the graph on a new canvas board, where a pack placed them.
    fn draw(&self, item: &Value, user: &str, workspace: &str) -> Result<Value, String> {
        let wanted: BTreeMap<String, (f64, f64)> =
            serde_json::from_value(item["payload"]["patch"]["positions"].clone()).map_err(told)?;
        if wanted.is_empty() || wanted.len() > MOST_CARDS {
            return Err("this drawing has no nodes or too many".into());
        }
        let scope = self
            .retrieval
            .scope_in(user, workspace)
            .ok_or("this workspace is not open to you")?;
        let (cards, links) = self
            .store
            .with_read_conn(|conn| {
                let mut cards = Vec::new();
                let mut links = BTreeSet::new();
                for (id, (x, y)) in &wanted {
                    let Some(node) = visible(conn, id, &scope)? else {
                        continue;
                    };
                    cards.push(json!({
                        "x": (x * CARD_SPREAD.0).round(), "y": (y * CARD_SPREAD.1).round(),
                        "kind": "node", "nodeId": id,
                        "title": node["title"], "detail": node["type"],
                    }));
                    let options = TraverseOptions {
                        depth: 1,
                        limit: MOST_CARDS as i64,
                        allowed_workspaces: scope.allowed_workspaces.clone(),
                        include_legacy_global: scope.include_legacy_global,
                    };
                    for edge in traverse(conn, id, &options)?["edges"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        let end = |key: &str| edge[key].as_str().unwrap_or_default().to_owned();
                        links.insert((end("from"), end("to")));
                    }
                }
                Ok::<_, CoreError>((cards, links))
            })
            .map_err(told)?;
        let shown: BTreeSet<&str> = cards
            .iter()
            .filter_map(|card| card["nodeId"].as_str())
            .collect();
        let links: Vec<Value> = links
            .iter()
            .filter(|(from, to)| {
                from != to && shown.contains(from.as_str()) && shown.contains(to.as_str())
            })
            .map(|(from, to)| json!([format!("node:{from}"), format!("node:{to}")]))
            .collect();
        if shown.is_empty() {
            return Err("none of these nodes exist any more".into());
        }
        let board = format!("pack-{}", short_id(item));
        let content = json!({"schema": BOARD_SCHEMA, "cards": cards, "links": links}).to_string();
        let owner = Partition {
            owner: user.into(),
            workspace: workspace.into(),
        };
        let writer = self.retrieval.graph().ok_or("the graph is switched off")?;
        let name = item["title"].as_str().unwrap_or("Diagram");
        match writer
            .save_canvas_board(&owner, &board, name, 0, &content)
            .map_err(told)?
        {
            BoardSave::Saved(_) | BoardSave::Conflict(_) => Ok(json!({"board": board})),
        }
    }

    /// Keeps a deadline as something to do.
    fn remind(&self, item: &Value, user: &str, workspace: &str) -> Result<Value, String> {
        let asked = &item["payload"]["payload"];
        let said = asked["reminder"].as_str().unwrap_or_default().trim();
        let clause = asked["clause"].as_str().unwrap_or_default().trim();
        if said.is_empty() {
            return Err("this reminder has no day".into());
        }
        let title = [clause, said]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let metadata: Map<String, Value> = Map::from_iter([
            ("status".to_owned(), json!("open")),
            ("text".to_owned(), json!(title)),
            (
                "due".to_owned(),
                json!({"said": said, "on": written_day(said)}),
            ),
            ("obligations".to_owned(), asked["obligations"].clone()),
            ("source".to_owned(), item["provenance"]["pack"].clone()),
        ]);
        let id = format!("action:{}", short_id(item));
        let node = NodeSpec {
            id: id.clone(),
            node_type: "ActionItem".into(),
            title,
            metadata,
            owner: Some(user.to_owned()).filter(|user| !user.is_empty()),
            workspace_id: Some(workspace.to_owned()),
            visibility: Some("private".into()),
            ..NodeSpec::default()
        };
        self.retrieval
            .graph()
            .ok_or("the graph is switched off")?
            .commit(&MutationBatch::overlay(vec![node], Vec::new()))
            .map_err(told)?;
        Ok(json!({"node": id}))
    }
}

/// `2027년 1월 5일` and `2027-01-05` as a day.
fn written_day(said: &str) -> Option<String> {
    let mut numbers = said
        .split(|letter: char| !letter.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(str::parse::<u32>);
    let (year, month, day) = (
        numbers.next()?.ok()?,
        numbers.next()?.ok()?,
        numbers.next()?.ok()?,
    );
    let known = numbers.next().is_none()
        && (1900..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day);
    known.then(|| format!("{year:04}-{month:02}-{day:02}"))
}

impl ReviewEffects for PackEffects {
    fn handles(&self, kind: &str) -> bool {
        kind == PROPOSAL || kind == EFFECT
    }

    fn carry_out(
        &self,
        item: &Value,
        user: &str,
        workspace: Option<&str>,
    ) -> Result<Value, String> {
        if item["source"] != SOURCE {
            return Err("only an installed pack can suggest this".into());
        }
        let workspace = item["workspace_id"].as_str().or(workspace);
        let workspace = workspace.unwrap_or("personal");
        let payload = &item["payload"];
        if item["kind"] == EFFECT {
            return match payload["kind"].as_str().unwrap_or_default() {
                "reminder.draft" => self.remind(item, user, workspace),
                other => Err(format!("this version cannot carry out `{other}`")),
            };
        }
        let folder = || -> Result<Workspace, String> {
            if item["user_email"].as_str().unwrap_or_default() != user {
                return Err("Different proposal owner".into());
            }
            let resolved = self.folders.resolve(user, Some(workspace))?;
            if item["provenance"]["workspace_sha256"]
                .as_str()
                .is_some_and(|value| {
                    value != lattice_base::runtime::sha256_text(&resolved.root().to_string_lossy())
                })
            {
                return Err("Different proposal folder".into());
            }
            Ok(resolved)
        };
        if let Some(path) = payload["target"]["new_file"].as_str() {
            return Self::write_new(&folder()?, path, payload);
        }
        match payload["format"].as_str().unwrap_or_default() {
            "graph-mutation" if payload["patch"]["positions"].is_object() => {
                self.draw(item, user, workspace)
            }
            CELLS => Self::write_cells(&folder()?, payload),
            other => Err(format!("this version cannot apply `{other}`")),
        }
    }
}
