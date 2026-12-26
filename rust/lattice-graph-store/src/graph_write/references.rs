//! Which document was made from which source, and whether the copy still says what the source does.
//!
//! A change of a source writes its id to `graph_outbox` in the same commit. The transaction then
//! looks again at the references of those sources only, so a warning never waits for a sweep.

use std::collections::{BTreeMap, BTreeSet};

use lattice_base::pytext::parse_iso;
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};

use super::outbox::{read_epoch, read_outbox};
use super::seal::object_sql;
use super::spatial::Partition;
use super::GraphWriter;
use crate::decision_store::content_of;
use crate::learning_loop::node_effective_workspace;
use crate::temporal_state::node_temporal_states;
use crate::viewer_scope::{foreign_conversation_ids, normalize_viewer};

pub const REFERENCES_TABLE: &str = "document_references";
/// The kind of a board of the knowledge canvas.
pub const CANVAS: &str = "canvas";
/// The kind of a file that a tool made. Its id is the path in the workspace of the tools.
pub const FILE: &str = "file";
pub const MAX_REFERENCES: usize = 20_000;

pub(super) const CHANGES_TABLE: &str = "document_reference_changes";
pub(super) const TOUCH_PREFIX: &str = "reference:";
const MAX_FOLLOWED: usize = 10_000;
/// How far the position may lag behind before it is written without need.
const SPARE_COMMITS: usize = 64;
const COLUMNS: &str =
    "workspace, derived_kind, derived_id, derived_title, place, source_id, revision, \
     segment_id, state, recorded_at, changed_at";

pub(crate) fn ensure_reference_schema(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch(
        "CREATE TABLE IF NOT EXISTS document_references(
         owner TEXT NOT NULL, workspace TEXT NOT NULL,
         derived_kind TEXT NOT NULL, derived_id TEXT NOT NULL, derived_title TEXT NOT NULL,
         place TEXT NOT NULL, source_id TEXT NOT NULL, revision TEXT NOT NULL,
         segment_id TEXT NOT NULL, digest TEXT NOT NULL, outdated INTEGER NOT NULL,
         accepted TEXT NOT NULL DEFAULT '', state TEXT NOT NULL,
         recorded_at TEXT NOT NULL, changed_at TEXT,
         PRIMARY KEY(owner, workspace, derived_kind, derived_id, place, source_id, revision,
                     segment_id)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS document_references_source ON document_references(source_id);
         CREATE TABLE IF NOT EXISTS document_reference_position(
         id INTEGER PRIMARY KEY CHECK(id = 1), lineage TEXT NOT NULL, seq INTEGER NOT NULL,
         version INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS document_reference_changes(
         source_id TEXT PRIMARY KEY) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// One place of a document that says what a source says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceAsk {
    pub place: String,
    pub source_id: String,
    /// Names the version that was copied. Empty means the version of now.
    #[serde(default)]
    pub revision: String,
    /// The passage, or empty for the whole source.
    #[serde(default)]
    pub segment_id: String,
    /// Words of the source that the place rests on. They choose the passage and are not kept.
    #[serde(default)]
    pub quote: String,
    /// The title and summary that the place shows, when it keeps a copy of them. They are not kept.
    #[serde(skip)]
    pub copied: Option<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceState {
    Same,
    /// The source no longer says what was copied.
    Changed,
    /// Something newer replaced the source.
    Superseded,
    Missing,
}

impl ReferenceState {
    fn name(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Changed => "changed",
            Self::Superseded => "superseded",
            Self::Missing => "missing",
        }
    }

    fn named(name: &str) -> Self {
        match name {
            "same" => Self::Same,
            "superseded" => Self::Superseded,
            "missing" => Self::Missing,
            _ => Self::Changed,
        }
    }
}

/// An edge between a document and its source. It can be read from either end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub workspace: String,
    pub derived_kind: String,
    pub derived_id: String,
    pub derived_title: String,
    pub place: String,
    pub source_id: String,
    pub revision: String,
    pub segment_id: String,
    pub state: ReferenceState,
    pub recorded_at: String,
    pub changed_at: Option<String>,
}

fn reference(row: &Row<'_>) -> rusqlite::Result<Reference> {
    Ok(Reference {
        workspace: row.get(0)?,
        derived_kind: row.get(1)?,
        derived_id: row.get(2)?,
        derived_title: row.get(3)?,
        place: row.get(4)?,
        source_id: row.get(5)?,
        revision: row.get(6)?,
        segment_id: row.get(7)?,
        state: ReferenceState::named(&row.get::<_, String>(8)?),
        recorded_at: row.get(9)?,
        changed_at: row.get(10)?,
    })
}

/// A source as it is now.
struct Source {
    /// Hash of everything it says, or nothing when there is no such source.
    whole: Option<String>,
    superseded: bool,
}

impl Source {
    fn read(conn: &Connection, id: &str, now: &str) -> Result<Self, CoreError> {
        let whole = content_of(conn, id)?
            .map(|found| found.hash())
            .transpose()?;
        let states = node_temporal_states(
            conn,
            &[id.to_string()],
            parse_iso(Some(now)).unwrap_or(f64::MAX),
        )?;
        Ok(Self {
            whole,
            superseded: states.get(id).is_some_and(|state| state.is_superseded()),
        })
    }

    /// Names what a person looked at when they kept their copy.
    fn fingerprint(&self) -> String {
        let whole = self.whole.as_deref().unwrap_or("missing");
        format!("{whole}:{}", u8::from(self.superseded))
    }
}

/// The revision that names what a whole source says now, or nothing when there is none.
pub fn source_revision(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    let content = content_of(conn, id)?;
    Ok(content.map(|found| found.hash()).transpose()?.map(short))
}

/// What a source says now, for a person who may read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNow {
    pub revision: String,
    pub title: String,
    pub text: String,
}

/// Reads a source of a workspace, or nothing when this person may not or there is none.
pub fn source_now(
    conn: &Connection,
    reader: &Partition,
    id: &str,
) -> Result<Option<SourceNow>, CoreError> {
    let viewer = normalize_viewer(&reader.owner).unwrap_or_default();
    let ids = [id.to_string()];
    if node_effective_workspace(conn, id)?.as_deref() != Some(reader.workspace.as_str())
        || foreign_conversation_ids(conn, &ids, &viewer)?.contains(id)
    {
        return Ok(None);
    }
    let Some(content) = content_of(conn, id)? else {
        return Ok(None);
    };
    let revision = short(content.hash()?);
    let (title, text) = content.into_words();
    Ok(Some(SourceNow {
        revision,
        title,
        text,
    }))
}

fn short(mut hash: String) -> String {
    hash.truncate(24);
    hash
}

fn passages(conn: &Connection, source: &str) -> Result<Vec<(String, String)>, CoreError> {
    let mut statement =
        conn.prepare_cached("SELECT id, text FROM chunks WHERE source_node = ?1 ORDER BY rowid")?;
    let rows = statement.query_map([source], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether the source still holds a passage with this text, under any id.
fn holds(conn: &Connection, source: &str, segment: &str, digest: &str) -> Result<bool, CoreError> {
    let same: Option<String> = conn
        .prepare_cached("SELECT text FROM chunks WHERE id = ?1 AND source_node = ?2")?
        .query_row([segment, source], |row| row.get(0))
        .optional()?;
    if same.is_some_and(|text| sha256_text(&text) == digest) {
        return Ok(true);
    }
    Ok(passages(conn, source)?
        .iter()
        .any(|(_, text)| sha256_text(text) == digest))
}

fn state_of(
    conn: &Connection,
    source: &Source,
    id: &str,
    segment: &str,
    digest: &str,
    outdated: bool,
) -> Result<ReferenceState, CoreError> {
    let Some(whole) = &source.whole else {
        return Ok(ReferenceState::Missing);
    };
    let same = if segment.is_empty() {
        whole == digest
    } else {
        holds(conn, id, segment, digest)?
    };
    Ok(match (same, source.superseded && !outdated) {
        (_, true) => ReferenceState::Superseded,
        (true, false) => ReferenceState::Same,
        (false, false) => ReferenceState::Changed,
    })
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The passage that an ask means with the hash of its text. The hash is empty when the source
/// does not hold what the ask rests on.
fn pinned(
    conn: &Connection,
    source: &Source,
    ask: &ReferenceAsk,
) -> Result<(String, String), CoreError> {
    let Some(whole) = &source.whole else {
        return Ok((ask.segment_id.clone(), String::new()));
    };
    if !ask.segment_id.is_empty() {
        let digest = passages(conn, &ask.source_id)?
            .iter()
            .find(|(id, _)| *id == ask.segment_id)
            .map_or_else(String::new, |(_, text)| sha256_text(text));
        return Ok((ask.segment_id.clone(), digest));
    }
    let quote = squeezed(&ask.quote);
    if !quote.is_empty() {
        let found = passages(conn, &ask.source_id)?
            .into_iter()
            .find(|(_, text)| squeezed(text).contains(&quote));
        if let Some((id, text)) = found {
            return Ok((id, sha256_text(&text)));
        }
    }
    let current = match &ask.copied {
        Some(copied) => shows_source(conn, &ask.source_id, copied)?,
        None => ask.revision.is_empty() || whole.starts_with(&ask.revision),
    };
    let digest = if current {
        whole.clone()
    } else {
        String::new()
    };
    Ok((String::new(), digest))
}

/// Whether a copy of the title and summary, which may be cut short, is still what the source says.
fn shows_source(
    conn: &Connection,
    id: &str,
    (title, summary): &(String, String),
) -> Result<bool, CoreError> {
    let (now_title, now_summary): (String, String) = conn
        .prepare_cached(
            "SELECT COALESCE(title, ''), COALESCE(summary, '') FROM nodes WHERE id = ?1",
        )?
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let begins = |now: &str, shown: &str| now.trim().starts_with(shown.trim());
    let named = now_title.trim().is_empty() || begins(&now_title, title);
    Ok(named && begins(&now_summary, summary))
}

/// Writes the references of one document in place of those it had.
///
/// With `keep`, a reference that is already there stays as it was recorded. That is for documents
/// that are saved again without being made anew: saving a stale copy does not make it fresh.
#[allow(clippy::too_many_arguments)]
pub(super) fn replace(
    txn: &Transaction<'_>,
    now: &str,
    owner: &Partition,
    kind: &str,
    id: &str,
    title: &str,
    asks: &[ReferenceAsk],
    keep: bool,
) -> Result<(), CoreError> {
    if asks.len() > MAX_REFERENCES {
        return Err(CoreError::InvalidRequest("too many references".into()));
    }
    start(txn)?;
    let key = params![owner.owner, owner.workspace, kind, id];
    let had: BTreeSet<(String, String, String, String)> = txn
        .prepare_cached(
            "SELECT place, source_id, revision, segment_id FROM document_references \
             WHERE owner = ?1 AND workspace = ?2 AND derived_kind = ?3 AND derived_id = ?4",
        )?
        .query_map(key, |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut wanted = BTreeSet::new();
    let mut sources: BTreeMap<&str, Source> = BTreeMap::new();
    let mut stale = false;
    for ask in asks {
        let same = (
            ask.place.clone(),
            ask.source_id.clone(),
            ask.revision.clone(),
            ask.segment_id.clone(),
        );
        if keep && had.contains(&same) {
            wanted.insert(same);
            continue;
        }
        if !sources.contains_key(ask.source_id.as_str()) {
            sources.insert(&ask.source_id, Source::read(txn, &ask.source_id, now)?);
        }
        let source = &sources[ask.source_id.as_str()];
        let (segment, digest) = pinned(txn, source, ask)?;
        let revision = if ask.revision.is_empty() && !keep {
            source.whole.clone().map(short).unwrap_or_default()
        } else {
            ask.revision.clone()
        };
        let state = state_of(
            txn,
            source,
            &ask.source_id,
            &segment,
            &digest,
            source.superseded,
        )?;
        stale |= state != ReferenceState::Same;
        txn.prepare_cached(
            "INSERT OR REPLACE INTO document_references(owner, workspace, derived_kind, \
             derived_id, derived_title, place, source_id, revision, segment_id, digest, outdated, \
             state, recorded_at, changed_at) \
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )?
        .execute(params![
            owner.owner,
            owner.workspace,
            kind,
            id,
            title,
            ask.place,
            ask.source_id,
            revision,
            segment,
            digest,
            source.superseded,
            state.name(),
            now,
            (state != ReferenceState::Same).then_some(now),
        ])?;
        wanted.insert((ask.place.clone(), ask.source_id.clone(), revision, segment));
    }
    let mut gone = false;
    for (place, source, revision, segment) in had.difference(&wanted) {
        gone = true;
        txn.prepare_cached(
            "DELETE FROM document_references WHERE owner = ?1 AND workspace = ?2 \
             AND derived_kind = ?3 AND derived_id = ?4 AND place = ?5 AND source_id = ?6 \
             AND revision = ?7 AND segment_id = ?8",
        )?
        .execute(params![
            owner.owner,
            owner.workspace,
            kind,
            id,
            place,
            source,
            revision,
            segment
        ])?;
    }
    txn.execute(
        "UPDATE document_references SET derived_title = ?5 WHERE owner = ?1 AND workspace = ?2 \
         AND derived_kind = ?3 AND derived_id = ?4 AND derived_title IS NOT ?5",
        params![owner.owner, owner.workspace, kind, id, title],
    )?;
    if stale || gone {
        bump(txn)?;
    }
    Ok(())
}

pub(super) fn release(
    txn: &Transaction<'_>,
    owner: &Partition,
    kind: &str,
    id: &str,
) -> Result<bool, CoreError> {
    let gone = txn.execute(
        "DELETE FROM document_references WHERE owner = ?1 AND workspace = ?2 \
         AND derived_kind = ?3 AND derived_id = ?4",
        params![owner.owner, owner.workspace, kind, id],
    )? > 0;
    if gone {
        bump(txn)?;
    }
    Ok(gone)
}

fn bump(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE document_reference_position SET version = version + 1",
        [],
    )?;
    Ok(())
}

fn lineage_of(lineage: [u8; 16]) -> String {
    lattice_base::runtime::hex_lower(&lineage)
}

/// Follows the outbox from here on when nothing was followed before.
fn start(conn: &Connection) -> Result<(), CoreError> {
    let Some(epoch) = read_epoch(conn)? else {
        return Ok(());
    };
    conn.execute(
        "INSERT OR IGNORE INTO document_reference_position(id, lineage, seq, version) \
         VALUES(1, ?1, ?2, 1)",
        params![lineage_of(epoch.lineage), to_sql(epoch.seq)],
    )?;
    Ok(())
}

/// Forgets the position, because changes may have gone unseen while the triggers were away.
pub(super) fn look_at_all_again(conn: &Connection) -> Result<(), CoreError> {
    if object_sql(conn, "table", REFERENCES_TABLE)?.is_some() {
        conn.execute("UPDATE document_reference_position SET lineage = ''", [])?;
    }
    Ok(())
}

fn to_sql(seq: u64) -> i64 {
    i64::try_from(seq).unwrap_or(i64::MAX)
}

/// Rises whenever a state changes, so a reader can wait for the next change.
pub fn reference_version(conn: &Connection) -> Result<i64, CoreError> {
    Ok(conn
        .prepare_cached("SELECT version FROM document_reference_position")?
        .query_row([], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

/// The sources that changed since the last look, or `None` when all have to be looked at.
fn touched(
    conn: &Connection,
    lineage: &str,
    seq: i64,
) -> Result<Option<(BTreeSet<String>, usize)>, CoreError> {
    let Some(epoch) = read_epoch(conn)? else {
        return Ok(None);
    };
    let after = u64::try_from(seq).unwrap_or(0);
    if lineage_of(epoch.lineage) != lineage || epoch.seq < after {
        return Ok(None);
    }
    let entries = read_outbox(conn, after, MAX_FOLLOWED)?;
    let gap = entries.first().is_some_and(|first| first.seq != after + 1);
    if gap || entries.len() == MAX_FOLLOWED {
        return Ok(None);
    }
    let mut sources: BTreeSet<String> = conn
        .prepare_cached("SELECT source_id FROM document_reference_changes")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    sources.extend(
        entries
            .iter()
            .flat_map(|entry| &entry.effects)
            .filter_map(|touch| touch.kind.strip_prefix(TOUCH_PREFIX).map(str::to_string)),
    );
    Ok(Some((sources, entries.len())))
}

/// Looks again at the references of every source that the outbox names since the last look.
///
/// Returns how many references changed their state.
pub(super) fn follow(txn: &Transaction<'_>, now: &str) -> Result<usize, CoreError> {
    let position: Option<(String, i64)> = txn
        .prepare_cached("SELECT lineage, seq FROM document_reference_position")?
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((lineage, seq)) = position else {
        return Ok(0);
    };
    let sources = match touched(txn, &lineage, seq)? {
        Some((sources, behind)) if sources.is_empty() && behind < SPARE_COMMITS => return Ok(0),
        Some((sources, _)) => sources,
        None => txn
            .prepare("SELECT DISTINCT source_id FROM document_references")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?,
    };
    let mut changed = 0;
    for source in &sources {
        changed += recheck(txn, source, now)?;
    }
    if !sources.is_empty() {
        txn.execute("DELETE FROM document_reference_changes", [])?;
    }
    if let Some(epoch) = read_epoch(txn)? {
        txn.execute(
            "UPDATE document_reference_position SET lineage = ?1, seq = ?2, \
             version = version + ?3",
            params![
                lineage_of(epoch.lineage),
                to_sql(epoch.seq),
                i64::from(changed > 0)
            ],
        )?;
    }
    Ok(changed)
}

struct Held {
    key: [String; 8],
    digest: String,
    outdated: bool,
    accepted: String,
    state: ReferenceState,
}

fn recheck(txn: &Transaction<'_>, id: &str, now: &str) -> Result<usize, CoreError> {
    let held: Vec<Held> = txn
        .prepare_cached(
            "SELECT owner, workspace, derived_kind, derived_id, place, source_id, revision, \
             segment_id, digest, outdated, accepted, state FROM document_references \
             WHERE source_id = ?1",
        )?
        .query_map([id], |row| {
            Ok(Held {
                key: [
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ],
                digest: row.get(8)?,
                outdated: row.get(9)?,
                accepted: row.get(10)?,
                state: ReferenceState::named(&row.get::<_, String>(11)?),
            })
        })?
        .collect::<Result<_, _>>()?;
    if held.is_empty() {
        return Ok(0);
    }
    let source = Source::read(txn, id, now)?;
    let fingerprint = source.fingerprint();
    let mut changed = 0;
    for one in held {
        let mut state = state_of(txn, &source, id, &one.key[7], &one.digest, one.outdated)?;
        if one.accepted == fingerprint {
            state = ReferenceState::Same;
        }
        if state == one.state {
            continue;
        }
        changed += 1;
        let [owner, workspace, kind, derived, place, source_id, revision, segment] = &one.key;
        txn.prepare_cached(
            "UPDATE document_references SET state = ?9, changed_at = ?10 \
             WHERE owner = ?1 AND workspace = ?2 AND derived_kind = ?3 AND derived_id = ?4 \
             AND place = ?5 AND source_id = ?6 AND revision = ?7 AND segment_id = ?8",
        )?
        .execute(params![
            owner,
            workspace,
            kind,
            derived,
            place,
            source_id,
            revision,
            segment,
            state.name(),
            (state != ReferenceState::Same).then_some(now),
        ])?;
    }
    Ok(changed)
}

fn accept(
    txn: &Transaction<'_>,
    now: &str,
    owner: &Partition,
    kind: &str,
    id: &str,
    source: Option<&str>,
) -> Result<usize, CoreError> {
    let sources: BTreeSet<String> = txn
        .prepare_cached(
            "SELECT source_id FROM document_references WHERE owner = ?1 AND workspace = ?2 \
             AND derived_kind = ?3 AND derived_id = ?4 AND state <> 'same' \
             AND (?5 IS NULL OR source_id = ?5)",
        )?
        .query_map(
            params![owner.owner, owner.workspace, kind, id, source],
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?;
    let mut ended = 0;
    for source in &sources {
        let kept = Source::read(txn, source, now)?.fingerprint();
        ended += txn.execute(
            "UPDATE document_references SET accepted = ?6, state = 'same', changed_at = NULL \
             WHERE owner = ?1 AND workspace = ?2 AND derived_kind = ?3 AND derived_id = ?4 \
             AND source_id = ?5 AND state <> 'same'",
            params![owner.owner, owner.workspace, kind, id, source, kept],
        )?;
    }
    Ok(ended)
}

impl GraphWriter {
    /// Records from which sources a document was made just now. Earlier ones are replaced.
    pub fn bind_references(
        &self,
        owner: &Partition,
        kind: &str,
        id: &str,
        title: &str,
        asks: &[ReferenceAsk],
    ) -> Result<(), CoreError> {
        let now = self.clock.now_iso();
        self.write_txn(|txn| replace(txn, &now, owner, kind, id, title, asks, false))
    }

    /// Forgets the sources of a document. Returns whether it had any.
    pub fn release_references(
        &self,
        owner: &Partition,
        kind: &str,
        id: &str,
    ) -> Result<bool, CoreError> {
        self.write_txn(|txn| release(txn, owner, kind, id))
    }

    /// Keeps the copy as it is although its sources moved on. The next change warns again.
    ///
    /// Returns how many warnings that ends, or `None` when something changed after `seen`, the
    /// version that the person decided on.
    pub fn accept_references(
        &self,
        owners: &[Partition],
        kind: &str,
        id: &str,
        source: Option<&str>,
        seen: i64,
    ) -> Result<Option<usize>, CoreError> {
        let now = self.clock.now_iso();
        self.write_txn(|txn| {
            if reference_version(txn)? != seen {
                return Ok(None);
            }
            let mut ended = 0;
            for owner in owners {
                ended += accept(txn, &now, owner, kind, id, source)?;
            }
            if ended > 0 {
                bump(txn)?;
            }
            Ok(Some(ended))
        })
    }

    fn references_where(
        &self,
        owner: &str,
        condition: &str,
        values: [&str; 2],
    ) -> Result<Vec<Reference>, CoreError> {
        self.follow_references()?;
        self.store.with_read_conn(|conn| {
            let sql = format!(
                "SELECT {COLUMNS} FROM document_references WHERE owner = ?1 AND {condition} \
                 ORDER BY changed_at DESC, workspace, derived_kind, derived_id, place, source_id, \
                 segment_id"
            );
            let mut statement = conn.prepare_cached(&sql)?;
            let found = statement.query_map(params![owner, values[0], values[1]], reference)?;
            Ok(found.collect::<Result<_, _>>()?)
        })
    }

    /// The sources of one document in every workspace of its owner.
    pub fn references_of(
        &self,
        owner: &str,
        kind: &str,
        id: &str,
    ) -> Result<Vec<Reference>, CoreError> {
        self.references_where(owner, "derived_kind = ?2 AND derived_id = ?3", [kind, id])
    }

    /// The documents that a person made from a source.
    pub fn references_to(&self, owner: &str, source: &str) -> Result<Vec<Reference>, CoreError> {
        self.references_where(owner, "source_id = ?2 AND ?3 = ''", [source, ""])
    }

    /// Every place whose source moved on.
    pub fn stale_references(&self, owner: &str) -> Result<Vec<Reference>, CoreError> {
        self.references_where(owner, "state <> 'same' AND ?2 = ?3", ["", ""])
    }

    /// Rises with every change of a state. A reader waits for the next one with it.
    pub fn references_version(&self) -> Result<i64, CoreError> {
        self.follow_references()?;
        self.store.with_read_conn(|conn| {
            if object_sql(conn, "table", REFERENCES_TABLE)?.is_none() {
                return Ok(0);
            }
            reference_version(conn)
        })
    }

    /// Catches up with commits that did not pass through this writer.
    fn follow_references(&self) -> Result<(), CoreError> {
        let behind = self.store.with_read_conn(|conn| {
            if object_sql(conn, "table", REFERENCES_TABLE)?.is_none() {
                return Ok(false);
            }
            let position: Option<(String, i64)> = conn
                .prepare_cached("SELECT lineage, seq FROM document_reference_position")?
                .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            let Some((lineage, seq)) = position else {
                return Ok(false);
            };
            Ok(touched(conn, &lineage, seq)?.is_none_or(|(sources, _)| !sources.is_empty()))
        })?;
        if behind {
            self.write_txn(|_| Ok(()))?;
        }
        Ok(())
    }
}
