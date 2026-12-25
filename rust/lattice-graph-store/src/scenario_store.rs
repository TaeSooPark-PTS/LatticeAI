use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::graph_write::clock::{Clock, SystemClock};
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;

/// A saved what-if scenario. The store keeps the models and assumptions without reading them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedScenario<M, A> {
    pub scenario_id: String,
    pub workspace_id: String,
    pub owner: String,
    pub title: String,
    pub models: Vec<M>,
    pub assumptions: Vec<A>,
    pub created_at: String,
    pub updated_at: String,
}

pub fn ensure_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS whatif_scenarios (
            scenario_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            owner TEXT NOT NULL,
            title TEXT NOT NULL,
            models_json TEXT NOT NULL,
            assumptions_json TEXT NOT NULL,
            local_only INTEGER NOT NULL DEFAULT 1 CHECK (local_only = 1),
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_whatif_ws ON whatif_scenarios(workspace_id, owner);",
    )?;
    let has_branches: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('whatif_scenarios') WHERE name = 'branch_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_branches {
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE whatif_scenarios ADD COLUMN parent_id TEXT;
             ALTER TABLE whatif_scenarios ADD COLUMN branch_json TEXT;
             COMMIT;",
        )?;
    }
    Ok(())
}

fn encode<T: Serialize>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|error| CoreError::Runtime(error.to_string()))
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, CoreError> {
    serde_json::from_str(text).map_err(|error| CoreError::Runtime(error.to_string()))
}

type ScenarioRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

fn hydrate<M: DeserializeOwned, A: DeserializeOwned>(
    row: ScenarioRow,
) -> Result<SavedScenario<M, A>, CoreError> {
    let (scenario_id, workspace_id, owner, title, models, assumptions, created_at, updated_at) =
        row;
    Ok(SavedScenario {
        scenario_id,
        workspace_id,
        owner,
        title,
        models: decode(&models)?,
        assumptions: decode(&assumptions)?,
        created_at,
        updated_at,
    })
}

const COLUMNS: &str = "scenario_id, workspace_id, owner, title, models_json, assumptions_json, created_at, updated_at";

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScenarioRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
    ))
}

pub fn save_scenario<M, A>(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
    title: &str,
    models: &[M],
    assumptions: &[A],
) -> Result<SavedScenario<M, A>, CoreError>
where
    M: Serialize + DeserializeOwned,
    A: Serialize + DeserializeOwned,
{
    ensure_schema(conn)?;
    if models.is_empty() {
        return Err(CoreError::InvalidRequest(
            "a scenario needs at least one cost model".into(),
        ));
    }
    let at = SystemClock.now_iso();
    let scenario_id = format!(
        "scenario:{}",
        &sha256_text(&format!("{workspace_id}|{owner}|{title}|{at}"))[..16]
    );
    conn.execute(
        "INSERT INTO whatif_scenarios(scenario_id, workspace_id, owner, title, models_json,
                                      assumptions_json, local_only, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
        params![
            scenario_id,
            workspace_id,
            owner,
            title,
            encode(&models)?,
            encode(&assumptions)?,
            at
        ],
    )?;
    load_scenario(conn, workspace_id, owner, &scenario_id)?
        .ok_or_else(|| CoreError::InvalidRequest("scenario missing after insert".into()))
}

pub fn load_scenario<M: DeserializeOwned, A: DeserializeOwned>(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
    scenario_id: &str,
) -> Result<Option<SavedScenario<M, A>>, CoreError> {
    ensure_schema(conn)?;
    let row = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM whatif_scenarios
                 WHERE scenario_id = ?1 AND workspace_id = ?2 AND owner = ?3
                   AND branch_json IS NULL"
            ),
            params![scenario_id, workspace_id, owner],
            read_row,
        )
        .optional()?;
    row.map(hydrate).transpose()
}

pub fn list_scenarios<M: DeserializeOwned, A: DeserializeOwned>(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
) -> Result<Vec<SavedScenario<M, A>>, CoreError> {
    ensure_schema(conn)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM whatif_scenarios
         WHERE workspace_id = ?1 AND owner = ?2 AND branch_json IS NULL
         ORDER BY updated_at DESC, scenario_id"
    ))?;
    let rows = stmt
        .query_map(params![workspace_id, owner], read_row)?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().map(hydrate).collect()
}

/// A saved branch: values, formulas, a schedule and assumptions that differ from today.
///
/// Saving a changed branch adds a new one that names its parent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBranch<B> {
    pub scenario_id: String,
    pub workspace_id: String,
    pub owner: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub branch: B,
    pub created_at: String,
}

const BRANCH_COLUMNS: &str =
    "scenario_id, workspace_id, owner, title, parent_id, branch_json, created_at";

fn read_branch(row: &rusqlite::Row<'_>) -> rusqlite::Result<SavedBranch<String>> {
    Ok(SavedBranch {
        scenario_id: row.get(0)?,
        workspace_id: row.get(1)?,
        owner: row.get(2)?,
        title: row.get(3)?,
        parent_id: row.get(4)?,
        branch: row.get(5)?,
        created_at: row.get(6)?,
    })
}

impl SavedBranch<String> {
    fn opened<B: DeserializeOwned>(self) -> Result<SavedBranch<B>, CoreError> {
        Ok(SavedBranch {
            branch: decode(&self.branch)?,
            scenario_id: self.scenario_id,
            workspace_id: self.workspace_id,
            owner: self.owner,
            title: self.title,
            parent_id: self.parent_id,
            created_at: self.created_at,
        })
    }
}

pub fn save_branch<B: Serialize + DeserializeOwned>(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
    title: &str,
    parent_id: Option<&str>,
    branch: &B,
) -> Result<SavedBranch<B>, CoreError> {
    ensure_schema(conn)?;
    if let Some(parent) = parent_id {
        load_branch::<serde_json::Value>(conn, workspace_id, owner, parent)?
            .ok_or_else(|| CoreError::InvalidRequest("branch.not_found".into()))?;
    }
    let at = SystemClock.now_iso();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM whatif_scenarios", [], |row| {
        row.get(0)
    })?;
    let seed = sha256_text(&format!("{workspace_id}|{owner}|{title}|{at}|{count}"));
    let scenario_id = format!("branch:{}", seed.get(..16).unwrap_or(&seed));
    conn.execute(
        "INSERT INTO whatif_scenarios(scenario_id, workspace_id, owner, title, models_json,
                                      assumptions_json, local_only, created_at, updated_at,
                                      parent_id, branch_json)
         VALUES (?1, ?2, ?3, ?4, '[]', '[]', 1, ?5, ?5, ?6, ?7)",
        params![
            scenario_id,
            workspace_id,
            owner,
            title,
            at,
            parent_id,
            encode(branch)?
        ],
    )?;
    load_branch(conn, workspace_id, owner, &scenario_id)?
        .ok_or_else(|| CoreError::Runtime("the branch is missing after insert".into()))
}

pub fn load_branch<B: DeserializeOwned>(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
    scenario_id: &str,
) -> Result<Option<SavedBranch<B>>, CoreError> {
    ensure_schema(conn)?;
    conn.query_row(
        &format!(
            "SELECT {BRANCH_COLUMNS} FROM whatif_scenarios
             WHERE scenario_id = ?1 AND workspace_id = ?2 AND owner = ?3
               AND branch_json IS NOT NULL"
        ),
        params![scenario_id, workspace_id, owner],
        read_branch,
    )
    .optional()?
    .map(SavedBranch::opened)
    .transpose()
}

pub fn list_branches<B: DeserializeOwned>(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
) -> Result<Vec<SavedBranch<B>>, CoreError> {
    ensure_schema(conn)?;
    let mut statement = conn.prepare(&format!(
        "SELECT {BRANCH_COLUMNS} FROM whatif_scenarios
         WHERE workspace_id = ?1 AND owner = ?2 AND branch_json IS NOT NULL
         ORDER BY created_at DESC, scenario_id"
    ))?;
    let rows = statement
        .query_map(params![workspace_id, owner], read_branch)?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().map(SavedBranch::opened).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn a_table_from_before_branches_keeps_its_scenarios() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE whatif_scenarios (
                scenario_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, owner TEXT NOT NULL,
                title TEXT NOT NULL, models_json TEXT NOT NULL, assumptions_json TEXT NOT NULL,
                local_only INTEGER NOT NULL DEFAULT 1 CHECK (local_only = 1),
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO whatif_scenarios VALUES
                ('scenario:old', 'personal', 'me', '견적', '[1]', '[]', 1, 't', 't');",
        )
        .expect("old table");
        let costs = list_scenarios::<Value, Value>(&conn, "personal", "me").expect("costs");
        assert_eq!(costs.len(), 1);
        let saved =
            save_branch(&conn, "personal", "me", "만약", None, &json!({"a": 1})).expect("branch");
        assert_eq!(
            list_scenarios::<Value, Value>(&conn, "personal", "me").expect("costs"),
            costs
        );
        let id = &saved.scenario_id;
        assert_eq!(
            load_branch(&conn, "personal", "me", id).expect("load"),
            Some(saved.clone())
        );
        assert_eq!(
            load_branch::<Value>(&conn, "personal", "you", id).expect("other"),
            None
        );
        assert_eq!(
            load_scenario::<Value, Value>(&conn, "personal", "me", id).expect("cost"),
            None
        );
        assert!(save_branch(&conn, "personal", "me", "고아", Some("none"), &json!({})).is_err());
    }
}
