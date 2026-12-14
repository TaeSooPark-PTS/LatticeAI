use lattice_base::store::CoreError;
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};

const OWNER_LIMIT: i64 = 200;
const FIELDS: &str =
    "id, name, query, filters, pinned, revision, last_seen_at, created_at, updated_at";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sort {
    #[default]
    Auto,
    Newest,
    Relevance,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Visibility {
    Workspace,
    Private,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Filters {
    pub since: Option<String>,
    pub until: Option<String>,
    pub include_historical: bool,
    pub sort_by: Sort,
    pub visibility: Option<Visibility>,
    pub multi_hop: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Create {
    pub name: String,
    pub query: String,
    #[serde(default)]
    pub filters: Filters,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Update {
    pub name: Option<String>,
    pub query: Option<String>,
    pub filters: Option<Filters>,
    pub pinned: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Collection {
    pub id: String,
    pub name: String,
    pub query: String,
    pub filters: Filters,
    pub pinned: bool,
    pub revision: i64,
    pub last_seen_at: Option<f64>,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Owner {
    pub id: String,
    pub workspace: String,
}

pub(super) fn validate(name: &str, query: &str, filters: &Filters) -> bool {
    let timestamp = |value: &Option<String>| {
        value
            .as_deref()
            .and_then(|raw| lattice_base::pytext::parse_iso(Some(raw)))
    };
    let since = timestamp(&filters.since);
    let until = timestamp(&filters.until);
    !name.trim().is_empty()
        && name.len() <= 256
        && !query.trim().is_empty()
        && query.len() <= 2048
        && filters.since.is_some() == since.is_some()
        && filters.until.is_some() == until.is_some()
        && since.zip(until).is_none_or(|(start, end)| start < end)
}

fn collection(row: &Row<'_>) -> rusqlite::Result<Collection> {
    let filters: String = row.get(3)?;
    let filters = serde_json::from_str(&filters).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(Collection {
        id: row.get(0)?,
        name: row.get(1)?,
        query: row.get(2)?,
        filters,
        pinned: row.get(4)?,
        revision: row.get(5)?,
        last_seen_at: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

pub(super) fn list(conn: &Connection, owner: &Owner) -> Result<Vec<Collection>, CoreError> {
    let statement = conn.prepare(&format!(
        "SELECT {FIELDS} FROM saved_collections WHERE owner = ? AND workspace = ? ORDER BY pinned DESC, updated_at DESC, id"
    )).map_err(CoreError::from);
    let mut statement = match statement {
        Err(err) if err.is_missing_table("saved_collections") => return Ok(Vec::new()),
        other => other?,
    };
    let rows = statement.query_map(params![owner.id, owner.workspace], collection)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn find(
    conn: &Connection,
    owner: &Owner,
    id: &str,
) -> Result<Option<Collection>, CoreError> {
    match conn.query_row(
        &format!("SELECT {FIELDS} FROM saved_collections WHERE owner = ? AND workspace = ? AND id = ?"),
        params![owner.id, owner.workspace, id],
        collection,
    ).optional().map_err(CoreError::from) {
        Err(err) if err.is_missing_table("saved_collections") => Ok(None),
        result => result,
    }
}

fn encode(filters: &Filters) -> Result<String, CoreError> {
    serde_json::to_string(filters).map_err(|err| CoreError::Runtime(err.to_string()))
}

pub(super) fn create(
    txn: &Transaction<'_>,
    owner: Owner,
    input: Create,
    now: f64,
) -> Result<Option<Collection>, CoreError> {
    let count: i64 = txn.query_row(
        "SELECT count(*) FROM saved_collections WHERE owner = ?",
        [&owner.id],
        |row| row.get(0),
    )?;
    if count >= OWNER_LIMIT {
        return Ok(None);
    }
    let saved = Collection {
        id: lattice_auth::sessions::new_token(),
        name: input.name.trim().to_owned(),
        query: input.query,
        filters: input.filters,
        pinned: input.pinned,
        revision: 1,
        last_seen_at: None,
        created_at: now,
        updated_at: now,
    };
    txn.execute(
        "INSERT INTO saved_collections (id, owner, workspace, name, query, filters, pinned, revision, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![saved.id, owner.id, owner.workspace, saved.name, saved.query, encode(&saved.filters)?, saved.pinned, saved.revision, now, now],
    )?;
    Ok(Some(saved))
}

pub(super) enum Change {
    Saved(Collection),
    Missing,
    Invalid,
}

pub(super) fn update(
    txn: &Transaction<'_>,
    owner: &Owner,
    id: &str,
    patch: Update,
    now: f64,
) -> Result<Change, CoreError> {
    let Some(mut saved) = find(txn, owner, id)? else {
        return Ok(Change::Missing);
    };
    let name = patch.name.unwrap_or_else(|| saved.name.clone());
    let query = patch.query.unwrap_or_else(|| saved.query.clone());
    let filters = patch.filters.unwrap_or_else(|| saved.filters.clone());
    if !validate(&name, &query, &filters) {
        return Ok(Change::Invalid);
    }
    if query != saved.query || filters != saved.filters {
        saved.revision += 1;
        saved.last_seen_at = None;
    }
    saved.name = name.trim().to_owned();
    saved.query = query;
    saved.filters = filters;
    saved.pinned = patch.pinned.unwrap_or(saved.pinned);
    saved.updated_at = now;
    txn.execute("UPDATE saved_collections SET name = ?, query = ?, filters = ?, pinned = ?, revision = ?, last_seen_at = ?, updated_at = ? WHERE owner = ? AND workspace = ? AND id = ?",
        params![saved.name, saved.query, encode(&saved.filters)?, saved.pinned, saved.revision, saved.last_seen_at, now, owner.id, owner.workspace, id])?;
    Ok(Change::Saved(saved))
}

pub(super) fn delete(txn: &Transaction<'_>, owner: &Owner, id: &str) -> Result<bool, CoreError> {
    Ok(txn.execute(
        "DELETE FROM saved_collections WHERE owner = ? AND workspace = ? AND id = ?",
        params![owner.id, owner.workspace, id],
    )? == 1)
}

pub(super) fn seen(
    txn: &Transaction<'_>,
    owner: &Owner,
    id: &str,
    revision: i64,
    watermark: f64,
) -> Result<bool, CoreError> {
    Ok(txn.execute(
        "UPDATE saved_collections SET last_seen_at = MAX(COALESCE(last_seen_at, ?1), ?1) WHERE owner = ?2 AND workspace = ?3 AND id = ?4 AND revision = ?5",
        params![watermark, owner.id, owner.workspace, id, revision],
    )? == 1)
}
