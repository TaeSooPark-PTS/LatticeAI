use super::CoreError;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{Map, Value};

const SCHEMA: &str = r#"
CREATE TABLE workspace_revisions(id TEXT PRIMARY KEY, updated_at TEXT NOT NULL);
CREATE TABLE workspace_fields(
    revision TEXT NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL, scalar TEXT,
    PRIMARY KEY(revision,name)
) WITHOUT ROWID;
CREATE TABLE workspace_entries(
    revision TEXT NOT NULL, field TEXT NOT NULL, member TEXT NOT NULL,
    position INTEGER NOT NULL, payload TEXT NOT NULL,
    PRIMARY KEY(revision,field,member)
) WITHOUT ROWID;
CREATE VIEW workspace_os_state AS
SELECT r.id, (SELECT json_group_object(f.name,json(CASE f.kind
    WHEN 'array' THEN (SELECT json_group_array(json(e.payload) ORDER BY e.position)
        FROM workspace_entries e WHERE e.revision=r.id AND e.field=f.name)
    WHEN 'object' THEN (SELECT json_group_object(e.member,json(e.payload))
        FROM workspace_entries e WHERE e.revision=r.id AND e.field=f.name)
    ELSE f.scalar END)) FROM workspace_fields f WHERE f.revision=r.id) AS state_json,
    r.updated_at FROM workspace_revisions r;
CREATE TRIGGER workspace_insert INSTEAD OF INSERT ON workspace_os_state BEGIN
    SELECT CASE WHEN json_type(NEW.state_json) IS NOT 'object'
        THEN RAISE(ABORT,'workspace state must be an object') END;
    DELETE FROM workspace_entries WHERE revision=NEW.id;
    DELETE FROM workspace_fields WHERE revision=NEW.id;
    INSERT OR REPLACE INTO workspace_revisions VALUES(NEW.id,NEW.updated_at);
    INSERT INTO workspace_fields
        SELECT NEW.id,key,type,CASE WHEN type NOT IN ('array','object')
            THEN NEW.state_json -> fullkey END FROM json_each(NEW.state_json);
    INSERT INTO workspace_entries
        SELECT NEW.id,f.key,CAST(e.key AS TEXT),e.id,f.value -> e.fullkey
        FROM json_each(NEW.state_json) f,
        json_each(CASE WHEN f.type IN ('array','object') THEN f.value ELSE '[]' END) e;
END;
CREATE TRIGGER workspace_update INSTEAD OF UPDATE ON workspace_os_state BEGIN
    SELECT CASE WHEN NEW.id IS NOT OLD.id THEN RAISE(ABORT,'immutable workspace id') END;
    INSERT INTO workspace_os_state VALUES(NEW.id,NEW.state_json,NEW.updated_at);
END;
"#;

/// Reports whether a view or trigger is exactly one this version installs, by its whole statement.
pub fn is_schema_object(sql: &str) -> bool {
    SCHEMA
        .split("\nCREATE ")
        .map(|statement| statement.trim_end().trim_end_matches(';'))
        .any(|statement| {
            sql.strip_prefix("CREATE ")
                .is_some_and(|body| body == statement)
        })
}

fn schema_type(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT type FROM sqlite_master WHERE name='workspace_os_state'",
        [],
        |row| row.get(0),
    )
    .optional()
}

pub fn ensure_schema(conn: &mut Connection) -> rusqlite::Result<()> {
    if schema_type(conn)?.as_deref() == Some("view") {
        return Ok(());
    }
    let txn = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    migrate(&txn)?;
    txn.commit()
}

pub fn migrate(txn: &Transaction<'_>) -> rusqlite::Result<()> {
    let kind = schema_type(txn)?;
    if kind.as_deref() == Some("view") {
        return Ok(());
    }
    if kind.is_some() {
        txn.execute_batch("ALTER TABLE workspace_os_state RENAME TO workspace_os_legacy;")?;
    }
    txn.execute_batch(SCHEMA)?;
    if kind.is_some() {
        txn.execute_batch("INSERT INTO workspace_os_state SELECT id,state_json,updated_at FROM workspace_os_legacy;")?;
    }
    Ok(())
}

fn decode(text: &str) -> Result<Value, CoreError> {
    serde_json::from_str(text).map_err(|e| CoreError::Runtime(e.to_string()))
}

fn decode_column(row: &rusqlite::Row<'_>, column: usize) -> Result<Value, CoreError> {
    let text = row.get_ref(column)?.as_str().map_err(|error| {
        CoreError::Runtime(format!("invalid workspace column {column}: {error}"))
    })?;
    decode(text)
}

fn encode(value: &Value) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|e| CoreError::Runtime(e.to_string()))
}

/// Reads a consistent revision without constructing a second copy of the full document in SQLite.
pub fn read_current(conn: &Connection) -> Result<Option<Value>, CoreError> {
    let snapshot = if conn.is_autocommit() {
        Some(conn.unchecked_transaction()?)
    } else {
        None
    };
    let result = match schema_type(conn)?.as_deref() {
        None => None,
        Some("table") => conn
            .query_row(
                "SELECT state_json FROM workspace_os_state WHERE id='current'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|text| decode(&text))
            .transpose()?,
        _ => read_fields(conn)?,
    };
    if let Some(tx) = snapshot {
        tx.commit()?;
    }
    Ok(result)
}

fn read_fields(conn: &Connection) -> Result<Option<Value>, CoreError> {
    if !conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_revisions WHERE id='current')",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let mut fields = conn.prepare(
        "SELECT name,kind,scalar FROM workspace_fields WHERE revision='current' ORDER BY name",
    )?;
    let mut entries = conn.prepare(
        "SELECT member,position,payload FROM workspace_entries
         WHERE revision='current' AND field=?1 ORDER BY member",
    )?;
    let mut state = Map::new();
    let mut rows = fields.query([])?;
    while let Some(field) = rows.next()? {
        let name: String = field.get(0)?;
        let kind: String = field.get(1)?;
        let value = match kind.as_str() {
            "array" => {
                let mut data = Vec::new();
                let mut items = entries.query([&name])?;
                while let Some(item) = items.next()? {
                    let position: i64 = item.get(1)?;
                    data.push((position, decode_column(item, 2)?));
                }
                data.sort_unstable_by_key(|entry| entry.0);
                Value::Array(data.into_iter().map(|(_, item)| item).collect())
            }
            "object" => {
                let mut data = Map::new();
                let mut items = entries.query([&name])?;
                while let Some(item) = items.next()? {
                    data.insert(item.get(0)?, decode_column(item, 2)?);
                }
                Value::Object(data)
            }
            _ => decode_column(field, 2)?,
        };
        state.insert(name, value);
    }
    Ok(Some(Value::Object(state)))
}

/// Writes the existing normalized tables one member at a time inside the caller's transaction.
pub fn write_current(tx: &Transaction<'_>, state: &Value, updated: &str) -> Result<(), CoreError> {
    let object = state
        .as_object()
        .ok_or_else(|| CoreError::InvalidRequest("workspace state must be an object".into()))?;
    tx.execute("DELETE FROM workspace_entries WHERE revision='current'", [])?;
    tx.execute("DELETE FROM workspace_fields WHERE revision='current'", [])?;
    tx.execute(
        "INSERT OR REPLACE INTO workspace_revisions(id,updated_at) VALUES('current',?1)",
        [updated],
    )?;
    let mut fields = tx.prepare(
        "INSERT INTO workspace_fields(revision,name,kind,scalar) VALUES('current',?1,?2,?3)",
    )?;
    let mut entries = tx.prepare(
        "INSERT INTO workspace_entries(revision,field,member,position,payload)
         VALUES('current',?1,?2,?3,?4)",
    )?;
    for (key, value) in object {
        let mut insert = |member: &str, pos: usize, item: &Value| -> Result<(), CoreError> {
            let index = i64::try_from(pos).map_err(|e| CoreError::InvalidRequest(e.to_string()))?;
            entries.execute(params![key, member, index, encode(item)?])?;
            Ok(())
        };
        match value {
            Value::Array(items) => {
                fields.execute(params![key, "array", None::<String>])?;
                for (pos, item) in items.iter().enumerate() {
                    insert(&pos.to_string(), pos, item)?;
                }
            }
            Value::Object(items) => {
                fields.execute(params![key, "object", None::<String>])?;
                for (pos, (member, item)) in items.iter().enumerate() {
                    insert(member, pos, item)?;
                }
            }
            _ => {
                tx.execute(
                    "INSERT INTO workspace_fields(revision,name,kind,scalar)
                     VALUES('current',?1,json_type(?2),?2)",
                    params![key, encode(value)?],
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_writes_round_trip_through_the_legacy_view_and_roll_back() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_schema(&mut conn).unwrap();
        assert_eq!(read_current(&conn).unwrap(), None);
        let state = serde_json::json!({"array":(0..32).collect::<Vec<_>>(),"list":[true,false,null,1.5,[],{},{"a":"b"}],"nested":{"a.b":"string","empty":null},"missing":null,"f":false,"n":4,"s":"x","a":[],"o":{}});
        let tx = conn.transaction().unwrap();
        write_current(&tx, &state, "now").unwrap();
        assert_eq!(read_current(&tx).unwrap().unwrap(), state);
        tx.commit().unwrap();
        let json: String = conn
            .query_row("SELECT state_json FROM workspace_os_state", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(decode(&json).unwrap(), state);
        let tx = conn.transaction().unwrap();
        write_current(&tx, &serde_json::json!({}), "later").unwrap();
        tx.rollback().unwrap();
        assert_eq!(read_current(&conn).unwrap().unwrap(), state);
        conn.execute("UPDATE workspace_os_state SET state_json=?1", [json])
            .unwrap();
        assert_eq!(read_current(&conn).unwrap().unwrap(), state);
    }

    #[test]
    fn invalid_workspace_content_never_silently_replaces_a_field() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_schema(&mut conn).unwrap();
        let tx = conn.transaction().unwrap();
        write_current(&tx, &serde_json::json!({"items":[1]}), "now").unwrap();
        tx.execute("UPDATE workspace_entries SET payload=x'ff'", [])
            .unwrap();
        assert!(read_current(&tx).is_err());
        tx.execute("UPDATE workspace_entries SET payload='['", [])
            .unwrap();
        assert!(read_current(&tx).is_err());
    }

    #[test]
    fn only_the_installed_statements_are_schema_objects() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_schema(&mut conn).unwrap();
        let mut stmt = conn
            .prepare("SELECT sql FROM sqlite_master WHERE type IN ('view','trigger')")
            .unwrap();
        let objects: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(objects.len(), 3);
        assert!(objects.iter().all(|sql| is_schema_object(sql)));
        assert!(!is_schema_object(&objects[1].replace("DELETE", "SELECT")));
        assert!(!is_schema_object(""));
    }

    #[test]
    fn migration_preserves_types_order_and_legacy_writes() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE workspace_os_state(id TEXT PRIMARY KEY,state_json TEXT,updated_at TEXT)",
        )
        .unwrap();
        let state = r#"{"a":[false,true,null,1,2.3,"x",{},[],8,9,10,11],"b":{"a.b":"z","한글":true},"c":null,"d":[],"e":{},"f":"hello"}"#;
        conn.execute(
            "INSERT INTO workspace_os_state VALUES('current',?,'now')",
            [state],
        )
        .unwrap();
        ensure_schema(&mut conn).unwrap();
        ensure_schema(&mut conn).unwrap();
        let read = || {
            conn.query_row("SELECT state_json FROM workspace_os_state", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        assert_eq!(read(), state);
        conn.execute("UPDATE workspace_os_state SET state_json='{}'", [])
            .unwrap();
        assert_eq!(read(), "{}");
        assert!(conn
            .execute(
                "INSERT OR REPLACE INTO workspace_os_state VALUES('current','[]','later')",
                []
            )
            .is_err());
        assert_eq!(read(), "{}");
        assert_eq!(
            conn.query_row("SELECT state_json FROM workspace_os_legacy", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
            state
        );
    }

    #[test]
    fn malformed_legacy_state_rolls_back_the_entire_migration() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE workspace_os_state(id TEXT PRIMARY KEY,state_json TEXT,updated_at TEXT);
            INSERT INTO workspace_os_state VALUES('current','invalid','now')",
        )
        .unwrap();
        assert!(ensure_schema(&mut conn).is_err());
        assert_eq!(schema_type(&conn).unwrap().as_deref(), Some("table"));
    }
}
