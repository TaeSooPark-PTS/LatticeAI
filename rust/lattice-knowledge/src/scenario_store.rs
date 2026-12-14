use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::graph_write::clock::{Clock, SystemClock};
use crate::scenario::{Assumption, CostModel};
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedScenario {
    pub scenario_id: String,
    pub workspace_id: String,
    pub owner: String,
    pub title: String,
    pub models: Vec<CostModel>,
    pub assumptions: Vec<Assumption>,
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
    Ok(())
}

fn encode<T: Serialize>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|error| CoreError::Runtime(error.to_string()))
}

fn decode<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, CoreError> {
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

fn hydrate(row: ScenarioRow) -> Result<SavedScenario, CoreError> {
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

pub fn save_scenario(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
    title: &str,
    models: &[CostModel],
    assumptions: &[Assumption],
) -> Result<SavedScenario, CoreError> {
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

pub fn load_scenario(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
    scenario_id: &str,
) -> Result<Option<SavedScenario>, CoreError> {
    ensure_schema(conn)?;
    let row = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM whatif_scenarios
                 WHERE scenario_id = ?1 AND workspace_id = ?2 AND owner = ?3"
            ),
            params![scenario_id, workspace_id, owner],
            read_row,
        )
        .optional()?;
    row.map(hydrate).transpose()
}

pub fn list_scenarios(
    conn: &Connection,
    workspace_id: &str,
    owner: &str,
) -> Result<Vec<SavedScenario>, CoreError> {
    ensure_schema(conn)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM whatif_scenarios WHERE workspace_id = ?1 AND owner = ?2
         ORDER BY updated_at DESC, scenario_id"
    ))?;
    let rows = stmt
        .query_map(params![workspace_id, owner], read_row)?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().map(hydrate).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numeric::Decimal;

    #[test]
    fn scenarios_round_trip_and_stay_with_their_owner() {
        let conn = Connection::open_in_memory().expect("db");
        let model = CostModel {
            id: "A".into(),
            label: "A".into(),
            fixed: Decimal::from_int(100_000),
            per_unit: Decimal::from_int(1_000),
            currency: "KRW".into(),
            unit: "ea".into(),
            evidence: vec!["cell:a".into()],
        };
        let assumption = Assumption {
            name: "quantity".into(),
            value: Decimal::from_int(100),
            unit: "ea".into(),
        };
        let saved =
            save_scenario(&conn, "personal", "me", "Q1", &[model], &[assumption]).expect("save");
        let loaded = load_scenario(&conn, "personal", "me", &saved.scenario_id)
            .expect("load")
            .expect("found");
        assert_eq!(loaded, saved);
        assert!(
            load_scenario(&conn, "personal", "other", &saved.scenario_id)
                .expect("load")
                .is_none()
        );
        assert_eq!(
            list_scenarios(&conn, "personal", "me").expect("list").len(),
            1
        );
        assert!(save_scenario(&conn, "personal", "me", "empty", &[], &[]).is_err());
    }
}
