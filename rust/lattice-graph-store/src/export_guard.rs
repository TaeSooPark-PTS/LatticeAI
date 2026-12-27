//! Reads the current sharing rules for a result and its source before external use.

use rusqlite::{Connection, Statement};
use serde_json::{Map, Value};

pub fn private_visibility(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("private"))
}

/// A missing or malformed source, a cycle or a failed read cannot authorize an export.
pub struct ExportGuard<'a> {
    row: Statement<'a>,
}

impl<'a> ExportGuard<'a> {
    pub fn new(conn: &'a Connection) -> rusqlite::Result<Self> {
        let exists = |name| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [name],
                |r| r.get::<_, bool>(0),
            )
        };
        let (scope, projection) = if exists("nodes_v2")? {
            let column = |name: &str| {
                conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('nodes_v2') WHERE name=?1)",
                    [name],
                    |r| r.get::<_, bool>(0),
                )
            };
            let visibility = if column("visibility")? {
                "v.visibility"
            } else {
                "NULL"
            };
            let attrs = if column("attrs")? { "v.attrs" } else { "NULL" };
            (
                format!("{visibility}, {attrs}"),
                "LEFT JOIN nodes_v2 v ON v.id=n.id",
            )
        } else {
            ("NULL, NULL".into(), "")
        };
        let source = if exists("chunks")? {
            "(SELECT source_node FROM chunks WHERE id=n.id)"
        } else {
            "NULL"
        };
        let row = conn.prepare(&format!(
            "SELECT n.type, n.metadata_json, {scope}, {source} FROM nodes n {projection} WHERE n.id=?1"
        ))?;
        Ok(Self { row })
    }

    pub fn allows(
        &mut self,
        id: &str,
        permitted: impl Fn(&str, &Map<String, Value>) -> bool,
    ) -> bool {
        let mut current = id.to_owned();
        for _ in 0..16 {
            let Ok((kind, raw, visibility, attrs, chunk)) = self.row.query_row([&current], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            }) else {
                return false;
            };
            if visibility.is_some_and(|v| v.trim().eq_ignore_ascii_case("private")) {
                return false;
            }
            let mut source = chunk;
            for data in std::iter::once(raw.as_str()).chain(attrs.as_deref().filter(|v| *v != raw))
            {
                let Ok(meta) = serde_json::from_str::<Map<String, Value>>(data) else {
                    return false;
                };
                if private_visibility(meta.get("visibility")) || !permitted(&kind, &meta) {
                    return false;
                }
                if let Some(parent) = meta
                    .get("source_node")
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
                {
                    if source.as_deref().is_some_and(|other| other != parent) {
                        return false;
                    }
                    source = Some(parent.to_owned());
                }
            }
            let Some(parent) = source else {
                return true;
            };
            current = parent;
        }
        false
    }
}
