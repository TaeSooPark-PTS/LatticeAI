use std::collections::BTreeMap;

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::{as_id, broken, count, note_once, number, Ledger};
use crate::pack::{self, Cover};
use crate::replica::{self, digest, join, shown, Edit};
use crate::seal::Envelope;
use crate::{hex_id, parse_id, Error, Id, Result};

/// How much one page of edits holds at most.
const PAGE_BYTES: usize = 4 * 1024 * 1024;
const PAGE_EDITS: i64 = 512;
/// How many documents go into the graph in one transaction.
const BATCH: usize = 128;

/// One document of this device that may be shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDocument {
    /// The same on every device, for example `node:` and the id of the node.
    pub name: String,
    pub stamp: String,
    pub value: Vec<u8>,
}

/// What became of a document that was shared and is not offered any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// It is still here and only outside the present choice.
    Kept,
    /// It was deleted, or the owner wants it on this device only.
    Withdrawn,
}

/// What a document should become on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target<'a> {
    pub name: &'a str,
    /// The digest of the content that is expected here now. Nothing when it should not exist.
    pub expected: Option<Id>,
    pub stamp: &'a str,
    /// The new content. Empty to delete the document.
    pub value: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The owner changed the document in the meantime. It becomes an edit in the next round.
    Changed,
    /// It cannot be here yet, for the reason given.
    Blocked(String),
}

/// The documents of one workspace on this device.
pub trait Projection {
    /// Hands over every document that may be shared now.
    fn scan(&self, each: &mut dyn FnMut(LocalDocument) -> Result<()>) -> Result<()>;
    fn fate(&self, name: &str) -> Result<Fate>;
    /// Applies the targets in one transaction, each only when it finds what it expects.
    fn apply(&self, targets: &[Target<'_>]) -> Result<Vec<Outcome>>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Captured {
    pub edits: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Projected {
    pub applied: usize,
    pub waiting: usize,
}

/// Sealed edits in the order in which this device learned them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub edits: Vec<Envelope>,
    pub last: u64,
    pub more: bool,
}

/// A document that devices changed without knowing of each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub document: Id,
    pub name: String,
    pub branches: Vec<Edit>,
}

/// A document as the graph has it now.
struct Found {
    document: Id,
    value: Vec<u8>,
    stamp: String,
}

struct Row {
    name: Option<String>,
    shown: Option<Id>,
    clock: BTreeMap<Id, u64>,
}

fn clock_text(clock: &BTreeMap<Id, u64>) -> Result<String> {
    let named: BTreeMap<String, u64> = clock.iter().map(|(id, n)| (hex_id(*id), *n)).collect();
    serde_json::to_string(&named).map_err(|_| Error::Invalid)
}

fn read_clock(text: Option<&str>) -> Result<BTreeMap<Id, u64>> {
    let named: BTreeMap<String, u64> =
        serde_json::from_str(text.unwrap_or("{}")).map_err(|_| Error::Storage)?;
    named
        .iter()
        .map(|(id, n)| Ok((parse_id(id)?, *n)))
        .collect()
}

/// Which document a name stands for, in one workspace.
fn document_id(space: Id, name: &str) -> Id {
    digest(&[space.as_slice(), name.as_bytes()].concat())
}

fn row(conn: &Connection, space: Id, document: Id) -> Result<Option<Row>> {
    let found = conn
        .prepare_cached(
            "SELECT name, shown, clock FROM documents WHERE space = ?1 AND document = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![space.as_slice(), document.as_slice()], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<Vec<u8>>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .optional()
        })
        .map_err(broken)?;
    found
        .map(|(name, shown, clock)| {
            Ok(Row {
                name,
                shown: shown.map(as_id).transpose()?,
                clock: read_clock(clock.as_deref())?,
            })
        })
        .transpose()
}

fn heads(conn: &Connection, space: Id, key: &Id, document: Id) -> Result<Vec<Edit>> {
    let sealed: Vec<Vec<u8>> = conn
        .prepare_cached("SELECT sealed FROM heads WHERE space = ?1 AND document = ?2")
        .and_then(|mut rows| {
            rows.query_map(params![space.as_slice(), document.as_slice()], |row| {
                row.get(0)
            })?
            .collect()
        })
        .map_err(broken)?;
    let mut heads = Vec::with_capacity(sealed.len());
    for bytes in sealed {
        join(
            &mut heads,
            Edit::decrypt(space, key, &Envelope::from_bytes(&bytes)?)?,
        );
    }
    Ok(heads)
}

/// Joins an edit into the ledger and marks the document when the graph has to follow.
fn merge(
    txn: &Transaction<'_>,
    space: Id,
    key: &Id,
    edit: &Edit,
    origin: Option<Id>,
) -> Result<bool> {
    let document = edit.document;
    let mut after = heads(txn, space, key, document)?;
    if !join(&mut after, edit.clone()) {
        return Ok(false);
    }
    txn.prepare_cached("DELETE FROM heads WHERE space = ?1 AND document = ?2")
        .and_then(|mut delete| delete.execute(params![space.as_slice(), document.as_slice()]))
        .map_err(broken)?;
    for head in &after {
        let origin = (head == edit).then_some(origin).flatten();
        let sealed = head.encrypt(space, key)?.to_bytes();
        txn.prepare_cached(
            "INSERT INTO heads (space, document, origin, sealed) VALUES (?1, ?2, ?3, ?4)",
        )
        .and_then(|mut insert| {
            insert.execute(params![
                space.as_slice(),
                document.as_slice(),
                origin.map(|id| id.to_vec()),
                sealed
            ])
        })
        .map_err(broken)?;
    }
    let now = shown(&after).ok_or(Error::Invalid)?;
    let known = row(txn, space, document)?;
    let same = known.as_ref().and_then(|row| row.shown) == Some(now.digest());
    let branches = i64::try_from(after.len()).unwrap_or(i64::MAX);
    txn.prepare_cached(
        "INSERT INTO documents (space, document, pending, branches) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (space, document) DO UPDATE SET pending = excluded.pending, \
         branches = excluded.branches",
    )
    .and_then(|mut upsert| {
        upsert.execute(params![
            space.as_slice(),
            document.as_slice(),
            !same,
            branches
        ])
    })
    .map_err(broken)?;
    if same {
        settle(txn, space, document, now)?;
    }
    Ok(true)
}

/// Notes that the graph shows `edit` now.
fn settle(txn: &Transaction<'_>, space: Id, document: Id, edit: &Edit) -> Result<()> {
    txn.prepare_cached(
        "UPDATE documents SET shown = ?3, clock = ?4, pending = 0, blocked = NULL \
         WHERE space = ?1 AND document = ?2",
    )
    .and_then(|mut update| {
        update.execute(params![
            space.as_slice(),
            document.as_slice(),
            edit.digest().as_slice(),
            clock_text(&edit.clock).map_err(|_| rusqlite::Error::InvalidQuery)?
        ])
    })
    .map(|_| ())
    .map_err(broken)
}

fn set_name(txn: &Transaction<'_>, space: Id, document: Id, name: &str, scan: i64) -> Result<()> {
    txn.prepare_cached(
        "INSERT INTO documents (space, document, name, scan) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (space, document) DO UPDATE SET name = excluded.name, scan = excluded.scan",
    )
    .and_then(|mut upsert| {
        upsert.execute(params![space.as_slice(), document.as_slice(), name, scan])
    })
    .map(|_| ())
    .map_err(broken)
}

/// What a sealed edit carries: the name of the document and its content.
fn pack_value(name: &str, value: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(name.len())
        .unwrap_or(u32::MAX)
        .to_be_bytes()
        .to_vec();
    bytes.extend(name.as_bytes());
    bytes.extend(value);
    bytes
}

/// The name and the content inside an edit. A deletion has neither.
fn unpack_value(packed: &[u8]) -> Result<(&str, &[u8])> {
    let (size, rest) = packed.split_at_checked(4).ok_or(Error::Invalid)?;
    let size = u32::from_be_bytes(size.try_into().map_err(|_| Error::Invalid)?);
    let size = usize::try_from(size).map_err(|_| Error::Invalid)?;
    let (name, value) = rest.split_at_checked(size).ok_or(Error::Invalid)?;
    Ok((
        std::str::from_utf8(name).map_err(|_| Error::Invalid)?,
        value,
    ))
}

/// Refuses an edit whose content belongs to another document.
fn check_name(space: Id, edit: &Edit) -> Result<()> {
    if edit.is_deletion() || document_id(space, unpack_value(&edit.value)?.0) == edit.document {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

impl Conflict {
    /// The content of a branch, or nothing when the branch deleted the document.
    pub fn content(branch: &Edit) -> Option<&[u8]> {
        unpack_value(&branch.value).ok().map(|(_, value)| value)
    }
}

impl Ledger {
    /// Turns what changed on this device since the last time into edits.
    pub fn capture(&self, space: Id, projection: &dyn Projection, stamp: &str) -> Result<Captured> {
        self.change(|txn| {
            let key = self.key_of(txn, space)?.key;
            let scan: i64 = txn
                .query_row(
                    "SELECT COALESCE(MAX(scan), 0) + 1 FROM documents WHERE space = ?1",
                    [space.as_slice()],
                    |row| row.get(0),
                )
                .map_err(broken)?;
            let mut captured = Captured::default();
            projection.scan(&mut |local| {
                let document = document_id(space, &local.name);
                let value = pack_value(&local.name, &local.value);
                set_name(txn, space, document, &local.name, scan)?;
                let found = Found {
                    document,
                    value,
                    stamp: local.stamp,
                };
                if self.edit(txn, space, &key, found)? {
                    captured.edits += 1;
                }
                Ok(())
            })?;
            for (document, name) in missing(txn, space, scan)? {
                if projection.fate(&name)? == Fate::Kept {
                    continue;
                }
                let found = Found {
                    document,
                    value: Vec::new(),
                    stamp: stamp.to_owned(),
                };
                if self.edit(txn, space, &key, found)? {
                    captured.deletions += 1;
                }
            }
            Ok(captured)
        })
    }

    /// Makes an edit of what the graph shows, when the ledger does not know it yet.
    fn edit(&self, txn: &Transaction<'_>, space: Id, key: &Id, found: Found) -> Result<bool> {
        let Found {
            document,
            value,
            stamp,
        } = found;
        let known = row(txn, space, document)?;
        let content = digest(&value);
        if known.as_ref().and_then(|row| row.shown) == Some(content) {
            return Ok(false);
        }
        let heads = heads(txn, space, key, document)?;
        if let Some(head) = shown(&heads).filter(|head| head.value == value) {
            settle(txn, space, document, head)?;
            return Ok(false);
        }
        let clock = known.map(|row| row.clock).unwrap_or_default();
        let base = Edit {
            document,
            clock,
            stamp: String::new(),
            value: Vec::new(),
        };
        let seen = [&base];
        let all: Vec<Edit> = heads.iter().cloned().chain([base.clone()]).collect();
        let made = replica::next(&all, &seen, self.device(), document, stamp, value);
        merge(txn, space, key, &made, None)?;
        // WHY: the graph holds this change now, whichever branch it will show in the end.
        settle(txn, space, document, &made)?;
        let now = self::heads(txn, space, key, document)?;
        if shown(&now).map(Edit::digest) != Some(made.digest()) {
            txn.execute(
                "UPDATE documents SET pending = 1 WHERE space = ?1 AND document = ?2",
                params![space.as_slice(), document.as_slice()],
            )
            .map_err(broken)?;
        }
        Ok(true)
    }

    /// Takes sealed edits from a device. Nothing is kept when one of them is not genuine.
    pub fn receive(&self, space: Id, from: Id, edits: &[Envelope]) -> Result<usize> {
        self.change(|txn| {
            let key = self.key_of(txn, space)?.key;
            let mut changed = 0;
            for sealed in edits {
                let edit = Edit::decrypt(space, &key, sealed)?;
                check_name(space, &edit)?;
                changed += usize::from(merge(txn, space, &key, &edit, Some(from))?);
            }
            Ok(changed)
        })
    }

    /// The edits after `seq` that did not come from `except`.
    pub fn after(&self, space: Id, seq: u64, except: Option<Id>) -> Result<Page> {
        self.read(|conn| {
            let mut statement = conn
                .prepare_cached(
                    "SELECT seq, sealed, origin FROM heads WHERE space = ?1 AND seq > ?2 \
                     ORDER BY seq LIMIT ?3",
                )
                .map_err(broken)?;
            let mut rows = statement
                .query(params![space.as_slice(), number(seq), PAGE_EDITS])
                .map_err(broken)?;
            let (mut page, mut bytes, mut read) = (Page::default(), 0, 0);
            page.last = seq;
            while let Some(row) = rows.next().map_err(broken)? {
                let sealed: Vec<u8> = row.get(1).map_err(broken)?;
                if bytes > 0 && bytes + sealed.len() > PAGE_BYTES {
                    page.more = true;
                    return Ok(page);
                }
                read += 1;
                page.last = count(row.get(0).map_err(broken)?);
                let origin: Option<Vec<u8>> = row.get(2).map_err(broken)?;
                if except.is_none_or(|id| origin.as_deref() != Some(&id)) {
                    bytes += sealed.len();
                    page.edits.push(Envelope::from_bytes(&sealed)?);
                }
            }
            page.more = read == PAGE_EDITS;
            Ok(page)
        })
    }

    /// How far this device has read `device`, and `device` has been told, in one ledger file of it.
    pub fn cursor(&self, space: Id, device: Id, lineage: Id) -> Result<(u64, u64)> {
        self.read(|conn| {
            conn.query_row(
                "SELECT pulled, pushed FROM cursors \
                 WHERE space = ?1 AND device = ?2 AND lineage = ?3",
                params![space.as_slice(), device.as_slice(), lineage.as_slice()],
                |row| Ok((count(row.get(0)?), count(row.get(1)?))),
            )
            .optional()
            .map(Option::unwrap_or_default)
            .map_err(broken)
        })
    }

    pub fn set_cursor(
        &self,
        space: Id,
        device: Id,
        lineage: Id,
        (pulled, pushed): (u64, u64),
    ) -> Result<()> {
        self.change(|txn| {
            txn.execute(
                "INSERT INTO cursors (space, device, lineage, pulled, pushed) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (space, device) DO UPDATE SET \
                 lineage = excluded.lineage, pulled = excluded.pulled, pushed = excluded.pushed",
                params![
                    space.as_slice(),
                    device.as_slice(),
                    lineage.as_slice(),
                    number(pulled),
                    number(pushed)
                ],
            )
            .map(|_| ())
            .map_err(broken)
        })
    }

    /// Brings the graph to the state of the ledger, as far as the owner did not change it since.
    pub fn project(&self, space: Id, projection: &dyn Projection) -> Result<Projected> {
        let mut done = Projected::default();
        // WHY: a relation can only be applied after both of its ends, which may be in this round.
        for _ in 0..2 {
            let pending = self.pending(space)?;
            if pending.is_empty() {
                break;
            }
            let before = done.applied;
            done.waiting = 0;
            for batch in pending.chunks(BATCH) {
                let (applied, waiting) = self.project_batch(space, projection, batch)?;
                done.applied += applied;
                done.waiting += waiting;
            }
            if done.waiting == 0 || done.applied == before {
                break;
            }
        }
        Ok(done)
    }

    fn pending(&self, space: Id) -> Result<Vec<Id>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT document FROM documents WHERE space = ?1 AND pending = 1")
                .map_err(broken)?;
            let rows = statement
                .query_map([space.as_slice()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(broken)?;
            rows.map(|id| as_id(id.map_err(broken)?)).collect()
        })
    }

    fn project_batch(
        &self,
        space: Id,
        projection: &dyn Projection,
        documents: &[Id],
    ) -> Result<(usize, usize)> {
        struct Wanted {
            edit: Edit,
            name: String,
            expected: Option<Id>,
        }
        let wanted: Vec<Wanted> = self.read(|conn| {
            let key = self.key_of(conn, space)?.key;
            let mut wanted = Vec::with_capacity(documents.len());
            for document in documents {
                let heads = heads(conn, space, &key, *document)?;
                let edit = shown(&heads).ok_or(Error::Invalid)?.clone();
                let known = row(conn, space, *document)?.ok_or(Error::Invalid)?;
                let name = match unpack_value(&edit.value) {
                    Ok((name, _)) => name.to_owned(),
                    Err(_) => known.name.unwrap_or_default(),
                };
                wanted.push(Wanted {
                    edit,
                    name,
                    expected: known.shown.filter(|shown| *shown != digest(&[])),
                });
            }
            Ok(wanted)
        })?;
        let mut targets = Vec::with_capacity(wanted.len());
        for want in &wanted {
            let content = unpack_value(&want.edit.value).map_or(&[][..], |(_, value)| value);
            targets.push(Target {
                name: &want.name,
                expected: want.expected,
                stamp: &want.edit.stamp,
                value: content,
            });
        }
        let outcomes = projection.apply(&targets)?;
        if outcomes.len() != wanted.len() {
            return Err(Error::Storage);
        }
        self.change(|txn| {
            let (mut applied, mut waiting) = (0, 0);
            for (want, outcome) in wanted.iter().zip(&outcomes) {
                let document = want.edit.document;
                match outcome {
                    Outcome::Done => {
                        if !want.name.is_empty() {
                            txn.execute(
                                "UPDATE documents SET name = ?3 WHERE space = ?1 AND document = ?2",
                                params![space.as_slice(), document.as_slice(), want.name],
                            )
                            .map_err(broken)?;
                        }
                        settle(txn, space, document, &want.edit)?;
                        applied += 1;
                    }
                    Outcome::Changed | Outcome::Blocked(_) => {
                        let reason = match outcome {
                            Outcome::Blocked(reason) => Some(reason.as_str()),
                            _ => None,
                        };
                        txn.execute(
                            "UPDATE documents SET blocked = ?3 WHERE space = ?1 AND document = ?2",
                            params![space.as_slice(), document.as_slice(), reason],
                        )
                        .map_err(broken)?;
                        waiting += 1;
                    }
                }
            }
            Ok((applied, waiting))
        })
    }

    /// The digest that [`Target::expected`] holds for a document with this name and content.
    pub fn content_digest(name: &str, value: &[u8]) -> Id {
        digest(&pack_value(name, value))
    }

    pub fn conflicts(&self, space: Id) -> Result<Vec<Conflict>> {
        self.read(|conn| {
            let key = self.key_of(conn, space)?.key;
            let documents: Vec<(Vec<u8>, Option<String>)> = conn
                .prepare(
                    "SELECT document, name FROM documents WHERE space = ?1 AND branches > 1 \
                     ORDER BY name",
                )
                .and_then(|mut rows| {
                    rows.query_map([space.as_slice()], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect()
                })
                .map_err(broken)?;
            documents
                .into_iter()
                .map(|(document, name)| {
                    let document = as_id(document)?;
                    Ok(Conflict {
                        document,
                        name: name.unwrap_or_default(),
                        branches: heads(conn, space, &key, document)?,
                    })
                })
                .collect()
        })
    }

    /// Ends a conflict with the branch that a person chose. The others stay in the history of the
    /// devices that made them.
    pub fn resolve(&self, space: Id, document: Id, branch: Id, stamp: &str) -> Result<()> {
        self.change(|txn| {
            let key = self.key_of(txn, space)?.key;
            let heads = heads(txn, space, &key, document)?;
            let chosen = heads.iter().find(|head| head.digest() == branch);
            let chosen = chosen.ok_or(Error::Invalid)?.value.clone();
            if heads.len() < 2 {
                return Err(Error::Conflict);
            }
            let all: Vec<&Edit> = heads.iter().collect();
            let made = replica::next(
                &heads,
                &all,
                self.device(),
                document,
                stamp.to_owned(),
                chosen,
            );
            merge(txn, space, &key, &made, None).map(|_| ())
        })
    }

    /// How many documents a workspace has, how many wait and how many are in conflict.
    pub fn tally(&self, space: Id) -> Result<(u64, u64, u64)> {
        self.read(|conn| {
            conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(pending), 0), COALESCE(SUM(branches > 1), 0) \
                 FROM documents WHERE space = ?1",
                [space.as_slice()],
                |row| Ok((count(row.get(0)?), count(row.get(1)?), count(row.get(2)?))),
            )
            .map_err(broken)
        })
    }
}

/// Shared documents that the last scan did not find.
fn missing(txn: &Transaction<'_>, space: Id, scan: i64) -> Result<Vec<(Id, String)>> {
    let gone = digest(&[]);
    let rows: Vec<(Vec<u8>, String)> = txn
        .prepare(
            "SELECT document, name FROM documents WHERE space = ?1 AND scan < ?2 \
             AND shown IS NOT NULL AND shown <> ?3 AND name IS NOT NULL",
        )
        .and_then(|mut rows| {
            rows.query_map(params![space.as_slice(), scan, gone.as_slice()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect()
        })
        .map_err(broken)?;
    rows.into_iter()
        .map(|(id, name)| Ok((as_id(id)?, name)))
        .collect()
}

/// What an imported pack changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    pub cover: Cover,
    pub edits: usize,
    pub changed: usize,
}

impl Ledger {
    /// The newest edits after `seq` in the clear, and where to go on, for a pack.
    pub fn edits_after(&self, space: Id, seq: u64) -> Result<(Vec<Edit>, u64)> {
        let key = self.space_key(space)?;
        let (mut edits, mut last) = (Vec::new(), seq);
        loop {
            let page = self.after(space, last, None)?;
            for sealed in &page.edits {
                edits.push(Edit::decrypt(space, &key, sealed)?);
            }
            last = page.last;
            if !page.more {
                return Ok((edits, last));
            }
        }
    }

    /// Takes a pack from a trusted device, once and as a whole.
    pub fn import_pack(&self, bytes: &[u8]) -> Result<Imported> {
        let peers = self.peers()?;
        let cover = pack::inspect(bytes, &peers)?;
        let key = self.space_key(cover.space)?;
        let (cover, delta) = pack::import(bytes, &peers, &key)?;
        self.change(|txn| {
            note_once(txn, "pack", cover.pack, &hex_id(cover.device))?;
            let mut changed = 0;
            let edits = delta.edits.len();
            for edit in delta.edits {
                check_name(cover.space, &edit)?;
                changed += usize::from(merge(txn, cover.space, &key, &edit, None)?);
            }
            Ok(Imported {
                cover,
                edits,
                changed,
            })
        })
    }
}
