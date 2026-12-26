//! Workflow runs that go on at another device, and large files that are fetched when needed.
//!
//! A run is stored here as moved before it is offered, and offered again after every break until
//! the other device has said that it has it. That device takes the same run only once.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::device_sync::shareable_in;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_platform_agent::governance::workflow_designer::transfer::{MovedRun, TransferError};
use lattice_sync::handoff::Handoff;
use lattice_sync::ledger::{Ledger, Space};
use lattice_sync::link::{Link, Message};
use lattice_sync::replica::digest;
use lattice_sync::seal::Envelope;
use lattice_sync::{hex_id, parse_id, Error, Id, Result};
use lattice_vault::files;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::service::Devices;

/// Runs that wait to be fetched or sent.
const OUT: &str = "run-out";
/// Runs that this device took over.
const IN: &str = "run-in";
/// Files with a run may be this large each, and twice that together.
const MOST_WITH_RUN: u64 = 4 * 1024 * 1024;
pub const MOST_FILE: u64 = 512 * 1024 * 1024;
/// How many missing files one answer names.
const MOST_ABSENT: usize = 200;
const PIECE: usize = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Leaving {
    device: String,
    space: String,
    name: String,
    run: String,
    /// The files that belong to the run, by their digest.
    files: Vec<String>,
    /// Whether the run may have reached the other device.
    offered: bool,
}

fn storage(error: &CoreError) -> Error {
    tracing::warn!("a file of a shared workspace was not found: {error}");
    Error::Storage
}

/// The original file of a node, when the node belongs to `space` and may be shared.
struct Original {
    file: Id,
    path: PathBuf,
}

/// Where the original of a node would be, whether or not this device has it.
fn digest_of(graph: &GraphWriter, space: &Space, node: &str) -> Result<Option<Id>> {
    let found = graph.store().with_read_conn(|conn| {
        if shareable_in(conn, node)?.as_deref() != Some(space.workspace.as_str()) {
            return Ok(None);
        }
        Ok(conn.query_row(
            "SELECT json_extract(metadata_json, '$.sha256') FROM nodes WHERE id = ?1",
            [node],
            |row| row.get::<_, Option<String>>(0),
        )?)
    });
    let digest = found.map_err(|error| storage(&error))?;
    Ok(digest.and_then(|digest| parse_id(&digest).ok()))
}

impl Devices {
    fn stored(&self, file: Id) -> Option<PathBuf> {
        let name = hex_id(file);
        let folder = self.parts.blobs.join(&name[..2]);
        let mut entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        entries
            .find(|entry| entry.file_name().to_string_lossy().starts_with(&name))
            .map(|entry| entry.path())
            .or_else(|| self.files().find(file))
    }

    fn original(&self, space: &Space, node: &str) -> Result<Option<Original>> {
        let Some(file) = digest_of(&self.parts.graph, space, node)? else {
            return Ok(None);
        };
        Ok(self.stored(file).map(|path| Original { file, path }))
    }

    /// Marks a waiting run as moved and keeps it until `device` has it.
    pub fn send_run(&self, ledger: &Ledger, run: &str, space: &Space, device: Id) -> Result<()> {
        ledger.space_for(space.id, device)?;
        let designer = &self.parts.designer;
        let moved = designer
            .take_run(run, &space.workspace)
            .map_err(|error| match error {
                TransferError::Missing => Error::Invalid,
                TransferError::NotWaiting => Error::Conflict,
                TransferError::NotGenuine | TransferError::Storage => Error::Storage,
            })?;
        let kept = self.keep_leaving(ledger, &moved, space, device);
        if kept.is_err() {
            // WHY: the run is only gone once it is kept for the other device.
            let back = designer.put_back(&moved);
            tracing::warn!(?back, "a run could not be prepared for another device");
        }
        kept
    }

    fn keep_leaving(
        &self,
        ledger: &Ledger,
        moved: &MovedRun,
        space: &Space,
        device: Id,
    ) -> Result<()> {
        let bytes = moved.to_bytes().map_err(|_| Error::Storage)?;
        let mut files = BTreeSet::new();
        for node in moved.nodes() {
            files.extend(self.original(space, &node)?.map(|found| hex_id(found.file)));
        }
        let leaving = Leaving {
            device: hex_id(device),
            space: hex_id(space.id),
            name: moved.name().to_owned(),
            run: String::from_utf8(bytes.clone()).map_err(|_| Error::Storage)?,
            files: files.into_iter().collect(),
            offered: false,
        };
        let note = serde_json::to_string(&leaving).map_err(|_| Error::Storage)?;
        ledger.once(OUT, digest(&bytes), &note)
    }

    /// Runs that are on their way, for the owner to see.
    pub fn leaving(&self, ledger: &Ledger) -> Result<Vec<Value>> {
        let notes = ledger.notes(OUT)?.into_iter();
        Ok(notes
            .filter_map(|(_, note)| serde_json::from_str::<Leaving>(&note).ok())
            .map(|leaving| json!({"device": leaving.device, "name": leaving.name}))
            .collect())
    }

    /// Puts back the runs that never left for a device that was revoked. One that was offered
    /// may go on there, so it stays moved.
    pub fn take_back(&self, ledger: &Ledger, device: Id) -> Result<()> {
        for (id, leaving) in self.leaving_for(ledger, device)? {
            if leaving.offered {
                continue;
            }
            let run = MovedRun::from_bytes(leaving.run.as_bytes()).map_err(|_| Error::Storage)?;
            self.parts
                .designer
                .put_back(&run)
                .map_err(|_| Error::Storage)?;
            ledger.undo(OUT, id)?;
        }
        Ok(())
    }

    /// Documents of a shared workspace whose original file is not on this device.
    pub fn absent_files(&self, space: &Space) -> Result<Vec<Value>> {
        let rows = self.parts.graph.store().with_read_conn(|conn| {
            let mut rows = conn.prepare(
                "SELECT id, title, json_extract(metadata_json, '$.sha256') FROM nodes \
                 WHERE json_extract(metadata_json, '$.sha256') IS NOT NULL ORDER BY id",
            )?;
            let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<(String, Option<String>, String)>>>()?)
        });
        let mut absent = Vec::new();
        for (node, title, digest) in rows.map_err(|error| storage(&error))? {
            let Ok(file) = parse_id(&digest) else {
                continue;
            };
            if self.stored(file).is_some()
                || digest_of(&self.parts.graph, space, &node)? != Some(file)
            {
                continue;
            }
            absent.push(json!({"node": node, "title": title}));
            if absent.len() == MOST_ABSENT {
                break;
            }
        }
        Ok(absent)
    }

    fn leaving_for(&self, ledger: &Ledger, device: Id) -> Result<Vec<(Id, Leaving)>> {
        let to = hex_id(device);
        let notes = ledger.notes(OUT)?.into_iter();
        Ok(notes
            .filter_map(|(id, note)| Some((id, serde_json::from_str::<Leaving>(&note).ok()?)))
            .filter(|(_, leaving)| leaving.device == to)
            .collect())
    }

    /// Seals a run with those of its files that the other device asked for.
    fn seal_run(
        &self,
        ledger: &Ledger,
        device: Id,
        id: Id,
        wanted: &BTreeSet<Id>,
    ) -> Result<Message> {
        let mut leaving = self.leaving_for(ledger, device)?.into_iter();
        let (_, mut leaving) = leaving.find(|(at, _)| *at == id).ok_or(Error::Invalid)?;
        if !leaving.offered {
            leaving.offered = true;
            let note = serde_json::to_string(&leaving).map_err(|_| Error::Storage)?;
            ledger.amend(OUT, id, &note)?;
        }
        let space = ledger.space_for(parse_id(&leaving.space)?, device)?;
        let (mut blobs, mut size) = (BTreeMap::new(), 0);
        for file in leaving.files.iter().map(|file| parse_id(file)) {
            let file = file?;
            let path = self.stored(file).filter(|_| wanted.contains(&file));
            let Some(path) = path else { continue };
            let length = files::open(&path).and_then(|found| found.size());
            let length = length.unwrap_or(u64::MAX);
            if length <= MOST_WITH_RUN && size + length <= 2 * MOST_WITH_RUN {
                size += length;
                blobs.insert(file, files::read(path).map_err(|_| Error::Storage)?);
            }
        }
        let handoff = Handoff {
            checkpoint: leaving.run.into_bytes(),
            blobs,
        };
        let sealed = handoff.export(&ledger.peers()?, device, &ledger.space_key(space.id)?)?;
        let head = json!({"id": hex_id(id), "space": leaving.space});
        Ok(Message::new("run", head).with_parts(vec![sealed.to_bytes()]))
    }

    fn missing_files(&self, message: &Message) -> Vec<String> {
        let files = message.head["files"].as_array().into_iter().flatten();
        files
            .filter_map(Value::as_str)
            .filter(|file| parse_id(file).is_ok_and(|id| self.stored(id).is_none()))
            .map(str::to_owned)
            .collect()
    }

    /// Takes over a run that another device sealed for this one.
    fn take_over(&self, ledger: &Ledger, device: Id, message: &Message) -> Result<()> {
        let space = ledger.space_for(field_id(message, "space")?, device)?;
        let key = ledger.space_key(space.id)?;
        let envelope = Envelope::from_bytes(message.body())?;
        let handoff = Handoff::import(&ledger.peers()?, device, &key, &envelope)?;
        let id = digest(&handoff.checkpoint);
        if id != field_id(message, "id")? {
            return Err(Error::Invalid);
        }
        if ledger.noted(IN, id)?.is_some() {
            return Ok(());
        }
        let run = MovedRun::from_bytes(&handoff.checkpoint).map_err(|_| Error::Invalid)?;
        let files = self.files();
        for (file, data) in &handoff.blobs {
            // WHY: a full cache must not lose the run. The file can be fetched again later.
            if let Err(error) = files.keep(*file, data) {
                tracing::info!("a file that came with a run was not kept: {error}");
            }
        }
        let owner = Some(space.owner.as_str()).filter(|owner| !owner.is_empty());
        self.parts
            .designer
            .place_run(&run, &space.workspace, owner)
            .map_err(|_| Error::Storage)?;
        ledger.once(IN, id, run.name())
    }

    /// Answers questions about runs and files. It blocks.
    pub(super) fn answer_move(
        &self,
        ledger: &Ledger,
        device: Id,
        message: &Message,
    ) -> Option<Result<Message>> {
        let done = || Message::new("done", Value::Null);
        Some(match message.kind.as_str() {
            "runs" => self.leaving_for(ledger, device).map(|runs| {
                let runs: Vec<Value> = runs
                    .iter()
                    .map(|(id, run)| json!({"id": hex_id(*id), "files": run.files}))
                    .collect();
                Message::new("runs", json!({ "runs": runs }))
            }),
            "run-get" => field_id(message, "id").and_then(|id| {
                let wanted = message.head["files"].as_array().into_iter().flatten();
                let wanted = wanted.filter_map(|file| parse_id(file.as_str()?).ok());
                self.seal_run(ledger, device, id, &wanted.collect())
            }),
            "run-has" => field_id(message, "id").and_then(|id| {
                let mut leaving = self.leaving_for(ledger, device)?.into_iter();
                leaving.find(|(at, _)| *at == id).ok_or(Error::Invalid)?;
                ledger.undo(OUT, id).map(|()| done())
            }),
            "run-files" => Ok(Message::new(
                "files",
                json!({"files": self.missing_files(message)}),
            )),
            "run" => self.take_over(ledger, device, message).map(|()| done()),
            "file" => self.read_piece(ledger, device, message),
            _ => return None,
        })
    }

    fn read_piece(&self, ledger: &Ledger, device: Id, message: &Message) -> Result<Message> {
        use std::io::{Read, Seek, SeekFrom};
        let space = ledger.space_for(field_id(message, "space")?, device)?;
        let node = message.head["node"].as_str().ok_or(Error::Invalid)?;
        let from = message.head["from"].as_u64().ok_or(Error::Invalid)?;
        let found = self.original(&space, node)?.ok_or(Error::Invalid)?;
        let mut file = files::open(found.path).map_err(|_| Error::Storage)?;
        let size = file.size().map_err(|_| Error::Storage)?;
        file.seek(SeekFrom::Start(from))
            .map_err(|_| Error::Storage)?;
        let mut piece = Vec::new();
        file.take(PIECE as u64)
            .read_to_end(&mut piece)
            .map_err(|_| Error::Storage)?;
        Ok(Message::new("piece", json!({ "size": size })).with_parts(vec![piece]))
    }

    async fn moving<T: Send + 'static>(
        self: &std::sync::Arc<Self>,
        work: impl FnOnce(&Self, &Ledger) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let devices = std::sync::Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let ledger = devices.ledger().map_err(|_| Error::Storage)?;
            work(&devices, &ledger)
        })
        .await
        .map_err(|_| Error::Storage)?
    }

    /// Sends the runs that wait for this device and fetches those that wait there.
    pub(super) async fn exchange_runs(self: &std::sync::Arc<Self>, link: &Link) -> Result<()> {
        let peer = link.peer();
        let leaving = self.moving(move |own, ledger| own.leaving_for(ledger, peer));
        for (id, leaving) in leaving.await? {
            let ask = Message::new("run-files", json!({"files": leaving.files}));
            let missing = link.call(&ask).await?;
            let missing = missing.head["files"].as_array().into_iter().flatten();
            let wanted: BTreeSet<Id> = missing
                .filter_map(|file| parse_id(file.as_str()?).ok())
                .collect();
            let sealed = self.moving(move |own, ledger| own.seal_run(ledger, peer, id, &wanted));
            link.call(&sealed.await?).await?;
            self.moving(move |_, ledger| ledger.undo(OUT, id)).await?;
        }
        let runs = link.call(&Message::new("runs", Value::Null)).await?;
        for run in runs.head["runs"].as_array().into_iter().flatten() {
            let asked = Message::new("run-files", run.clone());
            let missing = self.moving(move |own, _| Ok(own.missing_files(&asked)));
            let head = json!({"id": run["id"], "files": missing.await?});
            let sealed = link.call(&Message::new("run-get", head)).await?;
            self.moving(move |own, ledger| own.take_over(ledger, peer, &sealed))
                .await?;
            link.call(&Message::new("run-has", json!({"id": run["id"]})))
                .await?;
        }
        Ok(())
    }

    /// The original file of a node, from here or from a device that shares its workspace. A file
    /// that is fetched counts against the limit for files of other devices.
    pub async fn fetch_file(
        self: &std::sync::Arc<Self>,
        space: Id,
        node: String,
    ) -> Result<PathBuf> {
        let asked = node.clone();
        let (space, file, here) = self
            .moving(move |own, ledger| {
                let space = ledger.space(space)?;
                let file = digest_of(&own.parts.graph, &space, &asked)?.ok_or(Error::Invalid)?;
                let here = own.stored(file);
                Ok((space, file, here))
            })
            .await?;
        if let Some(path) = here {
            return Ok(path);
        }
        let mut last = Error::Unreachable;
        for device in space.members {
            let Ok(link) = self.connect(device).await else {
                continue;
            };
            let fetched = self.fetch_from(&link, space.id, &node, file).await;
            link.close();
            match fetched {
                Ok(path) => return Ok(path),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    async fn fetch_from(&self, link: &Link, space: Id, node: &str, file: Id) -> Result<PathBuf> {
        let mut data: Vec<u8> = Vec::new();
        loop {
            let head = json!({"space": hex_id(space), "node": node, "from": data.len()});
            let answer = link.call(&Message::new("file", head)).await?;
            let size = answer.head["size"].as_u64().ok_or(Error::Invalid)?;
            if size > MOST_FILE {
                return Err(Error::Denied);
            }
            if data.is_empty() {
                self.files().reserve(size)?;
            }
            let piece = answer.body();
            data.extend_from_slice(piece);
            let have = data.len() as u64;
            if have == size {
                break;
            }
            if piece.is_empty() || have > size {
                return Err(Error::Invalid);
            }
        }
        let files = self.files();
        tokio::task::spawn_blocking(move || files.keep(file, &data))
            .await
            .map_err(|_| Error::Storage)?
    }
}

fn field_id(message: &Message, name: &str) -> Result<Id> {
    parse_id(message.head[name].as_str().ok_or(Error::Invalid)?)
}
