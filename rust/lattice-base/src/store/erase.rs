//! Taking everything of one workspace out of a database, whatever tables it has.
//!
//! A table belongs to workspaces when it has a column that says so. New tables that follow this
//! are covered without being listed anywhere.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection};
use serde_json::Value;

use super::tables::state_files;
use super::CoreError;

const COLUMNS: &str = "('workspace_id', 'workspace')";

/// What tells that something belongs to an erased workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    pub workspace: String,
    /// Runs of agents and workflows that took place in it.
    pub runs: BTreeSet<String>,
    pub conversations: BTreeSet<String>,
    /// Its snapshots, workflows and so on, by the field that refers to one, like `snapshot_id`.
    pub items: BTreeMap<String, BTreeSet<String>>,
}

/// The field by which others refer to an entry of the list `list`.
fn reference_to(list: &str) -> String {
    let one = match list.strip_suffix("ies") {
        Some(stem) => format!("{stem}y"),
        None => list.strip_suffix('s').unwrap_or(list).to_owned(),
    };
    format!("{one}_id")
}

impl Marks {
    pub fn of(workspace: &str) -> Self {
        Self {
            workspace: workspace.to_owned(),
            ..Self::default()
        }
    }

    /// Whether `value` itself names the workspace, one of its runs or one of its conversations.
    pub fn name(&self, value: &Value) -> bool {
        let is = |keys: [&str; 2], known: &dyn Fn(&str) -> bool| {
            keys.iter()
                .any(|key| value[*key].as_str().is_some_and(known))
        };
        is(["workspace_id", "workspace"], &|id| id == self.workspace)
            || is(["run_id", "source_run"], &|id| self.runs.contains(id))
            || is(["conversation_id", "session"], &|id| {
                self.conversations.contains(id)
            })
            || (!self.names_another(value)
                && self.items.iter().any(|(field, ids)| {
                    let id = value[field.as_str()].as_str();
                    id.is_some_and(|id| ids.contains(id))
                }))
    }

    fn names_another(&self, value: &Value) -> bool {
        ["workspace_id", "workspace"].iter().any(|key| {
            let named = value[*key].as_str();
            named.is_some_and(|id| !id.is_empty() && id != self.workspace)
        })
    }

    /// Remembers the entries of the workspace in the lists of `document`, so that what only
    /// refers to one is found too. An id that an entry of others has as well is left alone.
    pub fn learn(&mut self, document: &Value) {
        let Some(fields) = document.as_object() else {
            return;
        };
        for (list, entries) in fields {
            if let Some(entries) = entries.as_array() {
                let (mine, others): (Vec<&Value>, Vec<&Value>) =
                    entries.iter().partition(|entry| self.name(entry));
                let others: BTreeSet<&str> = others
                    .iter()
                    .filter_map(|entry| entry["id"].as_str())
                    .collect();
                let ids: BTreeSet<String> = mine
                    .iter()
                    .filter_map(|entry| entry["id"].as_str())
                    .filter(|id| !id.is_empty() && !others.contains(id))
                    .map(str::to_owned)
                    .collect();
                if !ids.is_empty() {
                    self.items
                        .entry(reference_to(list))
                        .or_default()
                        .extend(ids);
                }
            } else {
                self.learn(entries);
            }
        }
    }

    /// Whether `item` belongs to the workspace, by what it says or by what a part of it says.
    pub fn own(&self, item: &Value) -> bool {
        let parts = item.as_object().into_iter().flat_map(|item| item.values());
        self.name(item)
            || parts
                .filter(|part| part.is_object())
                .any(|part| self.name(part))
    }

    /// Whether `key` is the name of the workspace, of a run or of a conversation.
    pub fn keyed(&self, key: &str) -> bool {
        key == self.workspace || self.runs.contains(key) || self.conversations.contains(key)
    }

    /// Takes everything of the workspace out of `value`, and says how much that was.
    pub fn prune(&self, value: &mut Value) -> usize {
        match value {
            Value::Array(items) => {
                let before = items.len();
                items.retain(|item| !self.own(item));
                let gone = before - items.len();
                gone + items.iter_mut().map(|item| self.prune(item)).sum::<usize>()
            }
            Value::Object(fields) => {
                let before = fields.len();
                fields.retain(|key, value| !self.keyed(key) && !self.name(value));
                let gone = before - fields.len();
                gone + fields
                    .values_mut()
                    .map(|value| self.prune(value))
                    .sum::<usize>()
            }
            _ => 0,
        }
    }
}

/// The entries of these tables are chained by hash, so taking one out would break the rest.
const CHAINED: &[&str] = &["audit_events"];

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The tables that name a workspace in each row, with the column that does.
fn tables(conn: &Connection) -> Result<Vec<(String, String)>, CoreError> {
    let mut statement = conn.prepare(&format!(
        "SELECT t.name, c.name FROM pragma_table_list AS t, pragma_table_info(t.name) AS c
         WHERE t.schema = 'main' AND t.type = 'table' AND c.name IN {COLUMNS}
         ORDER BY t.name"
    ))?;
    let found = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<(String, String)>, _>>()?;
    Ok(found
        .into_iter()
        .filter(|(table, _)| !CHAINED.contains(&table.as_str()))
        .collect())
}

/// Adds the runs, conversations and items of the workspace that the database names to `marks`.
pub fn gather(conn: &Connection, marks: &mut Marks) -> Result<(), CoreError> {
    for (table, column) in tables(conn)? {
        for (named, by_run) in [("run_id", true), ("conversation_id", false)] {
            if !conn.column_exists(None, table.as_str(), named)? {
                continue;
            }
            let (table, column) = (quoted(&table), quoted(&column));
            let found = conn
                .prepare(&format!(
                    "SELECT DISTINCT {named} FROM {table}
                     WHERE {column} = ?1 AND typeof({named}) = 'text' AND {named} <> ''"
                ))?
                .query_map(params![marks.workspace], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            if by_run {
                marks.runs.extend(found);
            } else {
                marks.conversations.extend(found);
            }
        }
    }
    for (table, name, text) in DOCUMENTS {
        for (key, stored) in documents(conn, table, name, text)? {
            if can_name_a_workspace(&key) {
                marks.learn(&serde_json::from_str(&stored).unwrap_or_default());
            }
        }
    }
    Ok(())
}

/// Deletes the rows of `workspace` in every table except those in `keep`.
pub fn erase_rows(conn: &Connection, workspace: &str, keep: &[&str]) -> Result<usize, CoreError> {
    let mut gone = 0;
    for (table, column) in tables(conn)? {
        if !keep.contains(&table.as_str()) {
            let (table, column) = (quoted(&table), quoted(&column));
            gone += conn.execute(
                &format!("DELETE FROM {table} WHERE {column} = ?1"),
                params![workspace],
            )?;
        }
    }
    Ok(gone)
}

/// Tables that hold whole documents, with their name and their text.
const DOCUMENTS: &[(&str, &str, &str)] = &[
    ("local_state", "name", "payload"),
    ("workspace_os_legacy", "id", "state_json"),
];

/// Files about the accounts and this device, which belong to no workspace.
const NOT_OF_A_WORKSPACE: &[&str] = &[
    state_files::USERS,
    state_files::SESSIONS,
    state_files::SSO_CONFIG,
    state_files::VPC_CONFIG,
    state_files::AUDIT_LOG,
    state_files::APPEARANCE,
    state_files::DEVICE_IDENTITY,
    state_files::DEVICE_SYNC_KEY,
    state_files::DEVICE_SETTINGS,
    "network_boundary.json",
    "brain_peers.json",
];

/// Whether the document `name`, or a copy put beside it, can hold something of a workspace.
pub fn can_name_a_workspace(name: &str) -> bool {
    !NOT_OF_A_WORKSPACE.iter().any(|known| {
        name.strip_prefix(known)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

fn documents(
    conn: &Connection,
    table: &str,
    name: &str,
    text: &str,
) -> Result<Vec<(String, String)>, CoreError> {
    if !conn.table_exists(None, table)? {
        return Ok(Vec::new());
    }
    let found = conn
        .prepare(&format!("SELECT {name}, {text} FROM {table}"))?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(found)
}

/// Takes what `marks` names out of the documents that a database holds as text.
pub fn erase_documents(conn: &Connection, marks: &Marks) -> Result<usize, CoreError> {
    let mut gone = 0;
    for (table, name, text) in DOCUMENTS {
        for (key, stored) in documents(conn, table, name, text)? {
            let Ok(mut document) = serde_json::from_str::<Value>(&stored) else {
                continue;
            };
            if can_name_a_workspace(&key) && marks.prune(&mut document) > 0 {
                conn.execute(
                    &format!("UPDATE {table} SET {text} = ?2 WHERE {name} = ?1"),
                    params![key, document.to_string()],
                )?;
                gone += 1;
            }
        }
    }
    Ok(gone)
}

/// How many rows still belong to `workspace`.
pub fn rows_left(conn: &Connection, workspace: &str) -> Result<usize, CoreError> {
    let mut left = 0;
    for (table, column) in tables(conn)? {
        let (table, column) = (quoted(&table), quoted(&column));
        let count: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?1"),
            params![workspace],
            |row| row.get(0),
        )?;
        left += usize::try_from(count).unwrap_or(0);
    }
    Ok(left)
}

/// Runs `work` on `conn` so that what it deletes is overwritten in the file and in the log.
pub fn without_trace<T>(
    conn: &mut Connection,
    work: impl FnOnce(&mut Connection) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let before: i64 = conn.query_row("PRAGMA secure_delete", [], |row| row.get(0))?;
    conn.query_row("PRAGMA secure_delete=ON", [], |_| Ok(()))?;
    let outcome = work(conn);
    let after = if before == 0 { "OFF" } else { "ON" };
    conn.query_row(&format!("PRAGMA secure_delete={after}"), [], |_| Ok(()))?;
    let outcome = outcome?;
    // WHY: a reader can keep the log from being emptied now, and then the next checkpoint does it.
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_document_loses_what_names_the_workspace() {
        let marks = Marks {
            workspace: "team".into(),
            runs: ["run-1".into()].into(),
            conversations: ["talk-1".into()].into(),
            ..Marks::default()
        };
        let mut state = json!({
            "active_workspace": "team",
            "workspaces": {"team": {"id": "team"}, "personal": {"id": "personal"}},
            "timeline": [
                {"event": "made", "payload": {"workspace_id": "team"}},
                {"event": "ran", "workspace_id": "personal", "steps": [{"run_id": "run-1"}, {}]},
                "team",
            ],
            "nested": {"found": [{"workspace": "team"}, {"conversation_id": "talk-1"}, {"n": 1}]},
        });
        assert_eq!(marks.prune(&mut state), 5);
        assert_eq!(
            state,
            json!({
                "active_workspace": "team",
                "workspaces": {"personal": {"id": "personal"}},
                "timeline": [
                    {"event": "ran", "workspace_id": "personal", "steps": [{}]},
                    "team",
                ],
                "nested": {"found": [{"n": 1}]},
            })
        );
        assert_eq!(marks.prune(&mut state), 0);
    }

    #[test]
    fn what_only_refers_to_an_item_of_the_workspace_goes_too() {
        let mut state = json!({
            "snapshots": [
                {"id": "shot-1", "workspace_id": "team"}, {"id": "shot-2"},
                {"id": "same", "workspace_id": "team"}, {"id": "same"},
            ],
            "device": {"activities": [{"id": "act-1", "workspace_id": "team"}]},
            "timeline": [
                {"payload": {"snapshot_id": "shot-1", "name": "theirs"}},
                {"payload": {"snapshot_id": "shot-2"}},
                {"payload": {"snapshot_id": "same"}},
                {"payload": {"activity_id": "act-1"}},
                {"payload": {"model_id": "shot-1"}},
                {"workspace_id": "personal", "snapshot_id": "shot-1"},
            ],
        });
        let mut marks = Marks::of("team");
        marks.learn(&state);
        marks.prune(&mut state);
        assert_eq!(
            state["snapshots"],
            json!([{"id": "shot-2"}, {"id": "same"}])
        );
        assert_eq!(
            state["timeline"],
            json!([
                {"payload": {"snapshot_id": "shot-2"}},
                {"payload": {"snapshot_id": "same"}},
                {"payload": {"model_id": "shot-1"}},
                {"workspace_id": "personal", "snapshot_id": "shot-1"},
            ])
        );
    }

    #[test]
    fn stored_documents_lose_it_too_and_accounts_do_not() {
        let conn = Connection::open_in_memory().unwrap();
        let state = r#"{"items":[{"workspace_id":"team"},{"workspace_id":"personal"}]}"#;
        conn.execute_batch("CREATE TABLE local_state(name TEXT, payload TEXT)")
            .unwrap();
        for name in ["invitations.json", "users.json"] {
            conn.execute(
                "INSERT INTO local_state VALUES(?1, ?2)",
                params![name, state],
            )
            .unwrap();
        }
        assert_eq!(erase_documents(&conn, &Marks::of("team")).unwrap(), 1);
        let left = |name: &str| -> String {
            let sql = "SELECT payload FROM local_state WHERE name = ?1";
            conn.query_row(sql, [name], |row| row.get(0)).unwrap()
        };
        assert_eq!(
            left("invitations.json"),
            r#"{"items":[{"workspace_id":"personal"}]}"#
        );
        assert_eq!(left("users.json"), state);
        assert!(!can_name_a_workspace("users.json.bak"));
        assert!(can_name_a_workspace("hooks_runs.json"));
    }

    #[test]
    fn only_the_rows_of_that_workspace_go() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE runs(workspace_id TEXT, run_id TEXT, conversation_id INTEGER);
             INSERT INTO runs VALUES('team', 'run-1', 7), ('personal', 'run-2', 8);
             CREATE TABLE notes(workspace_id TEXT, text TEXT);
             CREATE TABLE \"odd \"\"name\"(workspace TEXT, text TEXT);
             CREATE TABLE audit_events(workspace_id TEXT);
             CREATE TABLE plain(text TEXT);
             CREATE VIRTUAL TABLE found USING fts5(workspace, text);
             INSERT INTO notes VALUES('team', 'a'), ('personal', 'b'), (NULL, 'c');
             INSERT INTO \"odd \"\"name\" VALUES('team', 'a'), ('personal', 'b');
             INSERT INTO audit_events VALUES('team');
             INSERT INTO plain VALUES('team');",
        )
        .unwrap();
        let mut marks = Marks::of("team");
        gather(&conn, &mut marks).unwrap();
        assert_eq!(marks.runs, BTreeSet::from(["run-1".to_owned()]));
        assert!(marks.conversations.is_empty());
        assert_eq!(rows_left(&conn, "team").unwrap(), 3);
        let gone = without_trace(&mut conn, |conn| erase_rows(conn, "team", &["notes"])).unwrap();
        assert_eq!(gone, 2);
        assert_eq!(erase_rows(&conn, "team", &[]).unwrap(), 1);
        assert_eq!(rows_left(&conn, "team").unwrap(), 0);
        assert_eq!(rows_left(&conn, "personal").unwrap(), 3);
        for (table, rows) in [("audit_events", 1), ("plain", 1), ("notes", 2)] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, rows, "{table}");
        }
    }
}
