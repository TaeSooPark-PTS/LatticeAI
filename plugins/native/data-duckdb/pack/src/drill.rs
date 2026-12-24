//! The action `drill`: the rows behind one cell of a pivot table.

use lattice_pack_sdk::{Host, Outcome, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use data_parquet::schema::Column;

use crate::engine::{quoted, Session};
use crate::plan::{self, Axis, Filter, Fragment};
use crate::query::{collect, Export, Limits, Origin};
use crate::run::run;

fn default_rows() -> usize {
    200
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrillInput {
    #[serde(default)]
    pub names: Vec<String>,
    pub table: String,
    #[serde(default)]
    pub rows: Vec<Axis>,
    #[serde(default)]
    pub columns: Vec<Axis>,
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// Labels of the row, or nothing for the total of all rows.
    #[serde(default)]
    pub row_key: Option<Vec<Value>>,
    #[serde(default)]
    pub column_key: Option<Vec<Value>>,
    #[serde(default = "default_rows")]
    pub max_rows: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub export: Option<Export>,
}

#[derive(Serialize)]
struct DrillOutput<'a> {
    columns: Vec<Column>,
    rows: Vec<Value>,
    total_rows: u64,
    truncated: bool,
    sources: Vec<Origin<'a>>,
}

pub fn drill(host: &dyn Host, session: &mut Session, input: &DrillInput) -> PackResult<Outcome> {
    let statement = statement(session, input)?;
    let params = statement.duck_params()?;
    let limits = Limits {
        offset: input.offset,
        to_the_end: true,
        ..Limits::rows(input.max_rows)
    };
    let export = input.export.clone();
    let found = run(host, session.connection(), move |connection| {
        collect(connection, &statement.sql, params, &limits, export.as_ref())
    })?;
    let mut outcome = Outcome::of(&DrillOutput {
        columns: found.columns,
        rows: found.rows,
        total_rows: found.total.unwrap_or_default(),
        truncated: found.truncated,
        sources: vec![Origin::from(session.table(&input.table)?)],
    })?;
    outcome.files.extend(found.file);
    Ok(outcome)
}

fn statement(session: &Session, input: &DrillInput) -> PackResult<Fragment> {
    let table = session.table(&input.table)?;
    let Fragment {
        mut sql,
        mut params,
    } = plan::filters(table, &input.filters)?;
    let mut more = Vec::new();
    if let Some(key) = &input.row_key {
        more.extend(plan::matches(
            table,
            &input.rows,
            key,
            "row_key",
            &mut params,
        )?);
    }
    if let Some(key) = &input.column_key {
        more.extend(plan::matches(
            table,
            &input.columns,
            key,
            "column_key",
            &mut params,
        )?);
    }
    if !more.is_empty() {
        sql.push_str(if sql.is_empty() { " WHERE " } else { " AND " });
        sql.push_str(&more.join(" AND "));
    }
    Ok(Fragment {
        sql: format!("SELECT * FROM {}{sql}", quoted(&table.name)),
        params,
    })
}
