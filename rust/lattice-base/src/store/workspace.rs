use rusqlite::{Connection, Transaction, TransactionBehavior};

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
    use rusqlite::OptionalExtension;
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

#[cfg(test)]
mod tests {
    use super::*;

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
