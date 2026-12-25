//! Taking a snapshot of a data folder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fastcdc::v2020::StreamCDC;
use lattice_base::store::pages::PageSource;
use lattice_base::store::sealed::{databases, plain_databases};
use lattice_base::store::tables::state_files;
use lattice_vault::{files, sealed};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::packs::{name_of, PackWriter, Pieces, PIECE};
use super::{
    failed, to_json, unseal, vault_at, Capsule, CapsuleError, Progress, Result, Watch,
    CHUNK_CONTEXT, SCHEMA, SNAPSHOTS, SNAPSHOT_CONTEXT,
};
use crate::{hex_id, parse_id, Id};

/// How much of a database is one piece, whatever the size of its pages.
const PAGES: usize = 64 * 1024;
const SMALLEST: usize = 16 * 1024;
const USUAL: usize = 64 * 1024;
/// How many names one piece of a list holds.
const NAMES: usize = PAGES / 32;

/// What a backup leaves out, as [`state_files`] says of each: it can be computed again, it was
/// noticed within a day, a second copy of it would confuse the paired devices, or it says what
/// must not come back.
const LEFT_OUT: &[&str] = &[
    state_files::ANSWER_CACHE,
    state_files::PERCEPTION,
    state_files::OBSERVATION_SETTINGS,
    state_files::DEVICE_LEDGER,
    state_files::DEVICE_IDENTITY,
    state_files::DEVICE_SYNC_KEY,
    state_files::DEVICE_SETTINGS,
    state_files::SESSIONS,
    state_files::ERASURES,
];
/// Folders that hold copies or what can be built again.
const FOLDERS_LEFT_OUT: &[&str] = &[
    "ann",
    "backups",
    "sidecar_backups",
    state_files::WORKSPACE_EXPORTS,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A person asked for it.
    Manual,
    Daily,
    /// Taken by itself just before a restore replaced everything.
    BeforeRestore,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Form {
    File,
    Database { page_size: usize },
}

/// One file of the data folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Below the data folder, with `/` on every system.
    pub path: String,
    pub size: u64,
    form: Form,
    /// The pieces that hold the names of the pieces.
    lists: Vec<String>,
}

impl Entry {
    pub fn is_database(&self) -> bool {
        matches!(self.form, Form::Database { .. })
    }

    pub(super) fn page_size(&self) -> Option<usize> {
        match self.form {
            Form::Database { page_size } => Some(page_size),
            Form::File => None,
        }
    }
}

/// What a snapshot says about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub kind: Kind,
    pub taken_at: String,
    pub unix: i64,
    pub note: String,
    pub databases: usize,
    pub files: usize,
    /// The size of everything in it.
    pub bytes: u64,
    /// How much of that was in no earlier snapshot.
    pub new_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    schema: String,
    #[serde(flatten)]
    pub summary: Summary,
    pub entries: Vec<Entry>,
}

/// What a new snapshot is called and why it is taken.
pub struct Taken<'a> {
    pub kind: Kind,
    pub note: &'a str,
    pub at: &'a str,
    pub unix: i64,
}

/// Whether `relative` belongs in a backup.
pub(super) fn is_covered(relative: &Path) -> bool {
    let Some(first) = relative.iter().next().and_then(|part| part.to_str()) else {
        return false;
    };
    let copy_of = |name: &&str| {
        first
            .strip_prefix(*name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.') || rest.starts_with('-'))
    };
    !FOLDERS_LEFT_OUT.contains(&first) && !LEFT_OUT.iter().any(copy_of)
}

/// The databases and the other files of a data folder that a backup holds, below the folder.
pub(super) fn covered(root: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let below = |found: Vec<PathBuf>| -> Vec<PathBuf> {
        found
            .iter()
            .filter_map(|path| path.strip_prefix(root).ok())
            .filter(|relative| is_covered(relative))
            .map(Path::to_path_buf)
            .collect()
    };
    let content = files::content_files(root).map_err(failed("read", root))?;
    Ok((below(databases(root)?), below(content)))
}

fn path_text(relative: &Path) -> Result<String> {
    let parts: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
    parts.map(|parts| parts.join("/")).ok_or_else(|| {
        CapsuleError::Refused(format!("{} has no readable name", relative.display()))
    })
}

fn is_gone(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

struct Taking<'a> {
    capsule: &'a Capsule,
    packs: PackWriter,
    fresh: HashSet<Id>,
    progress: Progress,
    new_bytes: u64,
    watch: Watch<'a>,
}

impl Taking<'_> {
    /// Stores a piece unless it is there already.
    fn put(&mut self, plain: &[u8]) -> Result<Id> {
        let id = name_of(&self.capsule.names, plain)?;
        if self.capsule.index.get(&id).is_none() && self.fresh.insert(id) {
            let stored = sealed::seal(&self.capsule.key, CHUNK_CONTEXT, plain)?;
            self.packs.append(id, &stored)?;
            self.new_bytes += plain.len() as u64;
        }
        Ok(id)
    }

    fn advance(&mut self, bytes: usize) -> Result<()> {
        self.progress.done += bytes as u64;
        if (self.watch)(self.progress) {
            Ok(())
        } else {
            Err(CapsuleError::Stopped)
        }
    }

    fn lists(&mut self, pieces: &[Id]) -> Result<Vec<String>> {
        pieces
            .chunks(NAMES)
            .map(|names| self.put(names.as_flattened()).map(hex_id))
            .collect()
    }

    fn database(&mut self, relative: &Path, source: &PageSource) -> Result<Entry> {
        let mut pieces = Vec::new();
        let mut waiting = Zeroizing::new(Vec::with_capacity(PAGES + source.page_size()));
        source.for_each(|page| {
            waiting.extend_from_slice(page);
            if waiting.len() >= PAGES {
                pieces.push(self.put(&waiting)?);
                self.advance(waiting.len())?;
                waiting.clear();
            }
            Ok::<_, CapsuleError>(())
        })?;
        if !waiting.is_empty() {
            pieces.push(self.put(&waiting)?);
            self.advance(waiting.len())?;
        }
        Ok(Entry {
            path: path_text(relative)?,
            size: u64::from(source.count()) * source.page_size() as u64,
            form: Form::Database {
                page_size: source.page_size(),
            },
            lists: self.lists(&pieces)?,
        })
    }

    /// Stores one file. Returns nothing when it was deleted meanwhile.
    fn file(&mut self, root: &Path, relative: &Path) -> Result<Option<Entry>> {
        let path = root.join(relative);
        let reader = match files::open(&path) {
            Ok(reader) => reader,
            Err(error) if is_gone(&error) => return Ok(None),
            Err(error) => return Err(failed("read", &path)(error)),
        };
        let mut pieces = Vec::new();
        let mut size = 0;
        for cut in StreamCDC::new(reader, SMALLEST, USUAL, PIECE) {
            let cut = cut.map_err(|error| failed("read", &path)(std::io::Error::from(error)))?;
            let data = Zeroizing::new(cut.data);
            pieces.push(self.put(&data)?);
            size += data.len() as u64;
            self.advance(data.len())?;
        }
        Ok(Some(Entry {
            path: path_text(relative)?,
            size,
            form: Form::File,
            lists: self.lists(&pieces)?,
        }))
    }
}

pub(super) fn ids(folder: &Path) -> Result<Vec<String>> {
    let folder = folder.join(SNAPSHOTS);
    let entries = match std::fs::read_dir(&folder) {
        Err(error) if is_gone(&error) => return Ok(Vec::new()),
        entries => entries.map_err(failed("read", &folder))?,
    };
    let mut ids = Vec::new();
    for entry in entries {
        let path = entry.map_err(failed("read", &folder))?.path();
        let named = path.extension().is_some_and(|kind| kind == "snapshot");
        if let (true, Some(id)) = (named, path.file_stem().and_then(|stem| stem.to_str())) {
            ids.push(id.to_owned());
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

/// A name that sorts after the backups taken before, also after one of the same second.
fn next_id(taken: &[String], unix: i64, random: &str) -> String {
    let second = format!("{:012}-", unix.max(0));
    let last = taken.iter().rev().find_map(|id| id.strip_prefix(&second));
    let nth = last
        .and_then(|rest| u16::from_str_radix(rest.get(..4)?, 16).ok())
        .map_or(0, |last| last.saturating_add(1));
    format!("{second}{nth:04x}{random}")
}

impl Capsule {
    /// Takes a snapshot of the opened data folder `root` while the application goes on.
    ///
    /// Every database shows one moment of its own. All of them are fixed before the first file is
    /// read, so a file that a database names is there.
    pub fn take(&mut self, root: &Path, taken: &Taken<'_>, watch: Watch<'_>) -> Result<Summary> {
        vault_at(root)?;
        let waiting = plain_databases(root)?.len()
            + files::plain_files(root)
                .map_err(failed("read", root))?
                .len();
        if waiting > 0 {
            return Err(CapsuleError::Refused(
                "the data folder is not fully encrypted yet; restart the application first".into(),
            ));
        }
        let (stores, others) = covered(root)?;
        let sources = stores
            .into_iter()
            .filter(|relative| {
                let size = root.join(relative).metadata().map(|meta| meta.len());
                size.is_ok_and(|size| size > 0)
            })
            .map(|relative| {
                let source = PageSource::open(&root.join(&relative))?;
                Ok((relative, source))
            })
            .collect::<Result<Vec<_>>>()?;
        let pages: u64 = sources
            .iter()
            .map(|(_, source)| u64::from(source.count()) * source.page_size() as u64)
            .sum();
        let content: u64 = others
            .iter()
            .filter_map(|relative| root.join(relative).metadata().ok())
            .map(|meta| meta.len())
            .sum();
        let mut taking = Taking {
            packs: PackWriter::new(&self.folder)?,
            fresh: HashSet::new(),
            progress: Progress {
                done: 0,
                total: pages + content,
            },
            new_bytes: 0,
            capsule: self,
            watch,
        };
        let entries: Result<Vec<Entry>> = (|| {
            let mut entries = Vec::new();
            for (relative, source) in sources {
                entries.push(taking.database(&relative, &source)?);
            }
            for relative in &others {
                entries.extend(taking.file(root, relative)?);
            }
            Ok(entries)
        })();
        let Taking {
            packs, new_bytes, ..
        } = taking;
        packs.finish(&mut self.index)?;
        self.index.store(&self.folder, &self.key)?;
        let entries = entries?;
        let random = crate::random().map_err(|error| CapsuleError::Io(error.to_string()))?;
        let summary = Summary {
            id: next_id(&ids(&self.folder)?, taken.unix, &hex_id(random)[..8]),
            kind: taken.kind,
            taken_at: taken.at.into(),
            unix: taken.unix,
            note: taken.note.into(),
            databases: entries.iter().filter(|entry| entry.is_database()).count(),
            files: entries.iter().filter(|entry| !entry.is_database()).count(),
            bytes: entries.iter().map(|entry| entry.size).sum(),
            new_bytes,
        };
        let snapshot = Snapshot {
            schema: SCHEMA.into(),
            summary: summary.clone(),
            entries,
        };
        let stored = sealed::seal(&self.key, SNAPSHOT_CONTEXT, &to_json(&snapshot)?)?;
        sealed::replace(&self.snapshot_path(&summary.id), &stored)?;
        Ok(summary)
    }

    pub(super) fn snapshot_path(&self, id: &str) -> PathBuf {
        self.folder.join(SNAPSHOTS).join(format!("{id}.snapshot"))
    }

    /// Every snapshot, the oldest first. One that cannot be read stands with the reason.
    pub(super) fn all(&self) -> Result<Vec<(String, Result<Snapshot>)>> {
        let ids = ids(&self.folder)?.into_iter();
        Ok(ids.map(|id| (id.clone(), self.snapshot(&id))).collect())
    }

    /// The snapshots that can be read, the oldest first.
    pub fn snapshots(&self) -> Result<Vec<Summary>> {
        let all = self.all()?.into_iter();
        Ok(all
            .filter_map(|(_, snapshot)| snapshot.ok())
            .map(|snapshot| snapshot.summary)
            .collect())
    }

    pub fn snapshot(&self, id: &str) -> Result<Snapshot> {
        let known = |byte: u8| byte.is_ascii_hexdigit() || byte == b'-';
        if id.is_empty() || !id.bytes().all(known) {
            return Err(CapsuleError::Refused("there is no such backup".into()));
        }
        let path = self.snapshot_path(id);
        let stored = std::fs::read(&path).map_err(|error| {
            if is_gone(&error) {
                CapsuleError::Refused("there is no such backup".into())
            } else {
                failed("read", &path)(error)
            }
        })?;
        let plain = unseal(&self.key, SNAPSHOT_CONTEXT, &stored, "a snapshot")?;
        let snapshot: Snapshot = serde_json::from_slice(&plain)
            .map_err(|error| CapsuleError::Damaged(error.to_string()))?;
        // WHY: a file under another name would show one day as another.
        if snapshot.schema != SCHEMA || snapshot.summary.id != id {
            return Err(CapsuleError::Damaged("a snapshot has another name".into()));
        }
        Ok(snapshot)
    }

    pub(super) fn pieces(&self) -> Pieces<'_> {
        Pieces::new(&self.folder, &self.index, &self.key, &self.names)
    }

    /// The names of the pieces of `entry`, and of the lists they stand in.
    pub(super) fn names_in(
        &self,
        entry: &Entry,
        pieces: &mut Pieces<'_>,
    ) -> Result<(Vec<Id>, Vec<Id>)> {
        let damaged = || CapsuleError::Damaged("a list of pieces is not readable".into());
        let mut content = Vec::new();
        let mut lists = Vec::new();
        for list in &entry.lists {
            let list = parse_id(list).map_err(|_| damaged())?;
            let names = pieces.read(&list)?;
            let (names, []) = names.as_chunks::<32>() else {
                return Err(damaged());
            };
            content.extend_from_slice(names);
            lists.push(list);
        }
        Ok((content, lists))
    }
}

#[cfg(test)]
mod tests {
    use super::next_id;

    #[test]
    fn backups_of_one_second_keep_their_order() {
        let mut ids = vec![next_id(&[], 5, "ffffffff")];
        for random in ["99999999", "00000000"] {
            ids.push(next_id(&ids, 5, random));
        }
        ids.push(next_id(&ids, 6, "00000000"));
        assert!(ids.is_sorted(), "{ids:?}");
        assert!(ids[3].starts_with("000000000006-0000"));
    }
}
