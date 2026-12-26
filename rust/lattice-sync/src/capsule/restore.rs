//! Bringing a snapshot back, first beside the data folder's own files.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};

use lattice_base::store::pages::PageSink;
use lattice_base::store::{sealed, tables::state_files, CoreError};
use lattice_vault::files;
use zeroize::Zeroizing;

use super::packs::Pieces;
use super::place::{self, Waiting};
use super::snapshot::{is_covered, Entry};
use super::{
    failed, private_folder, remove_folder, sync_folder, vault_at, Capsule, CapsuleError, Progress,
    Result, Summary, Watch,
};
use crate::Id;

const GRAPH: &str = "knowledge_graph.sqlite";

/// Where an entry belongs below the data folder. A snapshot must not name a place outside of it,
/// nor one that the backups leave out.
pub(super) fn place_of(entry: &Entry) -> Result<PathBuf> {
    let path: PathBuf = entry.path.split('/').collect();
    let plain = path
        .components()
        .all(|part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(|name| !name.contains(['\\', ':']))));
    let known = if entry.is_database() {
        let first = path.iter().next().is_some_and(|first| first == "packs");
        first || path.components().count() == 1
    } else {
        files::holds_content(&path)
    };
    if plain && known && is_covered(&path) {
        Ok(path)
    } else {
        Err(CapsuleError::Damaged(format!(
            "a backup must not hold {}",
            entry.path
        )))
    }
}

struct Staging<'a> {
    capsule: &'a Capsule,
    pieces: Pieces<'a>,
    progress: Progress,
    watch: Watch<'a>,
}

impl Staging<'_> {
    fn advance(&mut self, bytes: usize) -> Result<()> {
        self.progress.done += bytes as u64;
        if (self.watch)(self.progress) {
            Ok(())
        } else {
            Err(CapsuleError::Stopped)
        }
    }

    fn content(&mut self, entry: &Entry) -> Result<Vec<Id>> {
        self.capsule
            .names_in(entry, &mut self.pieces)
            .map(|(content, _)| content)
    }

    fn database(&mut self, entry: &Entry, size: usize, staged: &Path) -> Result<()> {
        let mut sink = PageSink::create(staged, size)?;
        for id in self.content(entry)? {
            let piece = self.pieces.read(&id)?;
            if piece.len() % size != 0 {
                return Err(CapsuleError::Damaged(format!(
                    "{} has half a page",
                    entry.path
                )));
            }
            piece
                .chunks_exact(size)
                .try_for_each(|page| sink.write(page))?;
            self.advance(piece.len())?;
        }
        sink.finish()?;
        Ok(())
    }

    fn file(&mut self, entry: &Entry, belongs: &Path, staged: &Path) -> Result<()> {
        let output = File::create_new(staged).map_err(failed("create", staged))?;
        if belongs.extension().is_some_and(|kind| kind == "jsonl") {
            return self.lines(entry, belongs, staged, output);
        }
        let mut writer =
            files::Writer::new(belongs, BufWriter::new(output)).map_err(failed("write", staged))?;
        for id in self.content(entry)? {
            let piece = self.pieces.read(&id)?;
            writer.write_all(&piece).map_err(failed("write", staged))?;
            self.advance(piece.len())?;
        }
        let output = writer.finish().map_err(failed("write", staged))?;
        output
            .into_inner()
            .map_err(std::io::IntoInnerError::into_error)
            .and_then(|file| file.sync_all())
            .map_err(failed("write", staged))
    }

    /// The application appends to such a file, so each line gets a seal of its own.
    fn lines(
        &mut self,
        entry: &Entry,
        belongs: &Path,
        staged: &Path,
        mut output: File,
    ) -> Result<()> {
        let mut plain = Zeroizing::new(Vec::new());
        for id in self.content(entry)? {
            let piece = self.pieces.read(&id)?;
            plain.extend_from_slice(&piece);
            self.advance(piece.len())?;
        }
        let stored = match std::str::from_utf8(&plain) {
            Ok(text) => files::lines_to_store(belongs, text)?
                .into_owned()
                .into_bytes(),
            Err(_) => files::to_store(belongs, &plain)?.into_owned(),
        };
        output
            .write_all(&stored)
            .and_then(|()| output.sync_all())
            .map_err(failed("write", staged))
    }
}

/// Gives the restored graph a lineage of its own, so nothing that was computed from the graph that
/// it replaces is taken for its own.
fn renew_lineage(graph: &Path) -> Result<()> {
    let conn = sealed::connect_to_write(graph)?;
    lattice_graph_store::regenerate_lineage(&conn)?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .map_err(CoreError::from)?;
    Ok(())
}

/// Reads the snapshot `id` into a folder inside the opened data folder `root`, with the keys of
/// that folder. Nothing that is in use changes until the next start calls [`super::place`].
pub fn stage(root: &Path, capsule: &Capsule, id: &str, watch: Watch<'_>) -> Result<Summary> {
    if vault_at(root)?.intent() != lattice_vault::Intent::Protect {
        return Err(CapsuleError::Refused(
            "the keys of the data folder are being changed; restart the application first".into(),
        ));
    }
    let snapshot = capsule.snapshot(id)?;
    if place::is_placing(root)? {
        return Err(CapsuleError::Refused(
            "a restore is half done; restart the application first".into(),
        ));
    }
    let stage = root.join(super::STAGE);
    remove_folder(&stage)?;
    let data = stage.join(place::NEW);
    private_folder(&stage)?;
    private_folder(&data)?;
    let mut staging = Staging {
        capsule,
        pieces: capsule.pieces(),
        progress: Progress {
            done: 0,
            total: snapshot.summary.bytes,
        },
        watch,
    };
    let staged = (|| {
        for entry in &snapshot.entries {
            let below = place_of(entry)?;
            let staged = data.join(&below);
            if let Some(folder) = staged.parent() {
                private_folder(folder)?;
            }
            let before = staging.progress.done;
            match entry.page_size() {
                Some(size) => staging.database(entry, size, &staged)?,
                None => staging.file(entry, &root.join(&below), &staged)?,
            }
            if staging.progress.done - before != entry.size {
                return Err(CapsuleError::Damaged(format!(
                    "{} is not complete",
                    entry.path
                )));
            }
        }
        let graph = data.join(GRAPH);
        if graph.exists() {
            renew_lineage(&graph)?;
        }
        sync_folder(&data)?;
        place::set_waiting(root, &Waiting::ready(&snapshot.summary))
    })();
    if staged.is_err() {
        let _ = remove_folder(&stage);
    }
    staged.map(|()| snapshot.summary)
}

/// What stays as it is when it is there: what has happened is not undone by a restore, and a step
/// that was already taken must not be taken again. The restored copy goes beside it.
pub(super) fn kept_beside(relative: &Path, id: &str) -> Option<PathBuf> {
    match relative.to_str()? {
        "audit_events.sqlite" => Some(format!("backups/audit_events-{id}.sqlite").into()),
        name if name == lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME => {
            Some(format!("backups/durable_workflows-{id}.sqlite").into())
        }
        state_files::AUDIT_LOG => Some(format!("{}.restored-{id}", state_files::AUDIT_LOG).into()),
        _ => None,
    }
}
