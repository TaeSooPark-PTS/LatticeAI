use std::collections::{BTreeMap, HashMap, HashSet};

use lattice_base::store::CoreError;
use rusqlite::{Connection, OptionalExtension, Params};
use serde::Serialize;
use serde_json::Value;

use super::archive_tables::{array_rows, str_col};

#[derive(Default, Serialize)]
pub(super) struct ChangeCounts {
    pub(super) additions: usize,
    pub(super) unchanged: usize,
    pub(super) conflicts: Vec<String>,
}

#[derive(Default, Serialize)]
pub(super) struct MergeReport {
    pub(super) additions: usize,
    pub(super) unchanged: usize,
    pub(super) conflicts: usize,
    pub(super) tables: BTreeMap<&'static str, ChangeCounts>,
}

impl MergeReport {
    pub(super) fn tally(&mut self, table: &'static str) -> &mut ChangeCounts {
        self.tables.entry(table).or_default()
    }

    pub(super) fn summarize(&mut self) {
        for counts in self.tables.values_mut() {
            counts.conflicts.sort();
        }
        self.additions = self.tables.values().map(|v| v.additions).sum();
        self.unchanged = self.tables.values().map(|v| v.unchanged).sum();
        self.conflicts = self.tables.values().map(|v| v.conflicts.len()).sum();
    }
}

pub(super) fn import_row(
    conn: &Connection,
    tally: &mut ChangeCounts,
    table: &str,
    columns: &str,
    key: &str,
    values: impl Params + Copy,
) -> Result<(), CoreError> {
    if key.is_empty() {
        return Err(CoreError::InvalidRequest(format!(
            "Missing row ID in {table}."
        )));
    }
    let columns: Vec<_> = columns.split(", ").collect();
    let placeholders: Vec<_> = (1..=columns.len()).map(|i| format!("?{i}")).collect();
    let added = conn.execute(
        &format!(
            "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT DO NOTHING",
            columns.join(", "),
            placeholders.join(", "),
        ),
        values,
    )?;
    if added > 0 {
        tally.additions += 1;
        return Ok(());
    }
    let comparisons: Vec<_> = columns
        .iter()
        .zip(placeholders)
        .map(|(column, parameter)| format!("{column} IS {parameter}"))
        .collect();
    let identical: bool = conn.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM {table} WHERE {})",
            comparisons.join(" AND ")
        ),
        values,
        |row| row.get(0),
    )?;
    if identical {
        tally.unchanged += 1;
    } else {
        tally.conflicts.push(key.to_owned());
    }
    Ok(())
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Scope {
    owner: Option<String>,
    workspace: Option<String>,
}

impl Scope {
    fn from_row(row: &Value) -> Self {
        let mut scope = Self {
            owner: field(row, "owner_id").or_else(|| field(row, "owner")),
            workspace: field(row, "workspace_id"),
        };
        for key in ["metadata_json", "raw_json"] {
            if let Some(metadata) = row
                .get(key)
                .and_then(Value::as_str)
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            {
                scope.owner = scope
                    .owner
                    .or_else(|| field(&metadata, "owner_id").or_else(|| field(&metadata, "owner")));
                scope.workspace = scope.workspace.or_else(|| field(&metadata, "workspace_id"));
            }
        }
        scope
    }

    fn disagrees(&self, other: &Self) -> bool {
        let differs = |left: &Option<String>, right: &Option<String>| matches!((left, right), (Some(left), Some(right)) if left != right);
        differs(&self.owner, &other.owner) || differs(&self.workspace, &other.workspace)
    }
}

fn field(row: &Value, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn existing_scope(conn: &Connection, id: &str) -> Result<Option<Scope>, CoreError> {
    if let Some(scope) = conn
        .query_row(
            "SELECT owner_id, workspace_id FROM nodes_v2 WHERE id = ?1",
            [id],
            |row| {
                Ok(Scope {
                    owner: row.get(0)?,
                    workspace: row.get(1)?,
                })
            },
        )
        .optional()?
    {
        return Ok(Some(scope));
    }
    let scope = conn
        .query_row(
            "SELECT metadata_json, raw_json FROM nodes WHERE id = ?1",
            [id],
            |row| {
                Ok(Scope::from_row(&serde_json::json!({
                    "metadata_json": row.get::<_, String>(0)?,
                    "raw_json": row.get::<_, String>(1)?,
                })))
            },
        )
        .optional()?;
    Ok(scope)
}

#[derive(Default)]
pub(super) struct MergeScopes {
    incoming: HashMap<String, Scope>,
    mismatched: HashSet<String>,
}

impl MergeScopes {
    pub(super) fn new(conn: &Connection, data: &Value) -> Result<Self, CoreError> {
        let mut scopes = Self::default();
        for table in ["nodes", "nodes_v2"] {
            for row in array_rows(data, table) {
                let id = str_col(row, "id");
                scopes.incoming.insert(id, Scope::from_row(row));
            }
        }
        for (id, scope) in &scopes.incoming {
            if existing_scope(conn, id)?.is_some_and(|existing| existing != *scope) {
                scopes.mismatched.insert(id.clone());
            }
        }
        Ok(scopes)
    }

    pub(super) fn permits_node(&self, id: &str) -> bool {
        !self.mismatched.contains(id)
    }

    pub(super) fn permits_binding(
        &self,
        conn: &Connection,
        row: &Value,
        endpoints: &[&str],
    ) -> Result<bool, CoreError> {
        let row_scope = Scope::from_row(row);
        let mut first_scope: Option<Scope> = None;
        for field in endpoints {
            let id = str_col(row, field);
            if id.is_empty() || !self.permits_node(&id) {
                return Ok(false);
            }
            let scope = if let Some(scope) = self.incoming.get(&id) {
                scope.clone()
            } else if let Some(scope) = existing_scope(conn, &id)? {
                if scope != Scope::default() && row_scope != scope {
                    return Ok(false);
                }
                scope
            } else {
                return Ok(false);
            };
            if row_scope.disagrees(&scope)
                || first_scope
                    .as_ref()
                    .is_some_and(|first| first.disagrees(&scope))
            {
                return Ok(false);
            }
            first_scope.get_or_insert(scope);
        }
        Ok(true)
    }
}

pub(super) fn permits_parent(conn: &Connection, row: &Value) -> Result<bool, CoreError> {
    let metadata = lattice_base::pytext::safe_loads(row["metadata_json"].as_str());
    let key = lattice_graph_store::graph_write::chunk_parents::PARENT_ID_FIELD;
    let Some(parent) = metadata.get(key).and_then(Value::as_str) else {
        return Ok(true);
    };
    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'chunk_parents' AND type = 'table')", [], |row| row.get::<_, bool>(0))? {
        return Ok(true);
    }
    let bound = conn
        .query_row(
            "SELECT source_node FROM chunk_parents WHERE id = ?1",
            [parent],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(bound.is_none_or(|bound| row["source_node"].as_str() == Some(bound.as_str())))
}

pub(super) fn permits_vector_item(conn: &Connection, row: &Value) -> Result<bool, CoreError> {
    let bound = conn
        .query_row(
            "SELECT source_node FROM chunks WHERE id = ?1",
            [row["item_id"].as_str().unwrap_or_default()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(bound.is_none_or(|bound| row["source_node"].as_str() == Some(bound.as_str())))
}
