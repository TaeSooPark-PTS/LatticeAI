use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_base::runtime::lock;
use lattice_base::store::CoreError;
use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::{Connection, OptionalExtension};

use super::outbox::encode_effects;
use crate::withdrawals::record_mark;
use lattice_store_api::epoch::{GraphTouch, GLOBAL_SCOPE};

pub const TRACKED_TABLES: [&str; 8] = [
    "nodes_v2",
    "edges_v2",
    "chunks",
    "chunk_parents",
    "ingestion_provenance",
    "knowledge_sources",
    "entity_do_not_merge",
    "vector_embeddings",
];

/// Stored embeddings. Vector indexes follow the touches of this kind only.
pub const EMBEDDINGS_TABLE: &str = "vector_embeddings";

pub const TOUCH_TRIGGER_PREFIX: &str = "lattice_touch_";

/// A commit that withdraws more records of one table and scope than this names none of them, so
/// that one row of the log stays small. It then concerns the whole scope.
pub const NAMED_RECORDS: usize = 64;

const FUNCTIONS: [(&str, i32); 7] = [
    ("lattice_touch", 4),
    ("lattice_touch", 6),
    ("lattice_outbox_current", 0),
    ("lattice_outbox_bind", 1),
    ("lattice_outbox_effects", 0),
    ("lattice_outbox_now", 0),
    ("lattice_writer_mode", 0),
];

const MODE_ROW_PER_TOUCH: i64 = 1;
const MODE_ROW_PER_TXN: i64 = 2;

const APPEND_SQL: &str = "INSERT INTO graph_outbox(seq, at_ms, effects) \
     SELECT lattice_outbox_bind((SELECT COALESCE(MAX(seq), 0) + 1 FROM graph_outbox)), \
            lattice_outbox_now(), lattice_outbox_effects() \
     WHERE NOT EXISTS (SELECT 1 FROM graph_outbox WHERE seq = lattice_outbox_current())";
const WIDEN_SQL: &str = "UPDATE graph_outbox SET effects = lattice_outbox_effects() \
     WHERE seq = lattice_outbox_current() AND effects IS NOT lattice_outbox_effects()";

/// What one commit did to one table within one scope.
#[derive(Default)]
struct Change {
    withdrawn: bool,
    unattributed: bool,
    records: BTreeSet<String>,
}

impl Change {
    fn withdraw(&mut self, records: &[String]) {
        self.withdrawn = true;
        self.unattributed |= records.is_empty();
        if !self.unattributed {
            self.records
                .extend(records.iter().map(|record| record_mark(record)));
        }
        if self.unattributed || self.records.len() > NAMED_RECORDS {
            self.unattributed = true;
            self.records.clear();
        }
    }
}

#[derive(Default)]
struct TouchState {
    seq: Option<i64>,
    touches: BTreeMap<(String, String), Change>,
}

impl TouchState {
    fn clear(&mut self) {
        self.seq = None;
        self.touches.clear();
    }
}

type SharedState = Arc<Mutex<TouchState>>;

fn writer_mode(conn: &Connection) -> Option<i64> {
    conn.query_row("SELECT lattice_writer_mode()", [], |row| row.get(0))
        .ok()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn scope_of(ctx: &Context<'_>, index: usize) -> rusqlite::Result<String> {
    Ok(ctx
        .get::<Option<String>>(index)?
        .map(|scope| scope.trim().to_string())
        .filter(|scope| !scope.is_empty())
        .unwrap_or_else(|| GLOBAL_SCOPE.to_string()))
}

fn install_functions(conn: &Connection, state: &SharedState, mode: i64) -> Result<(), CoreError> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS;
    for arguments in [4, 6] {
        let touched = Arc::clone(state);
        conn.create_scalar_function("lattice_touch", arguments, flags, move |ctx| {
            let kind = ctx.get::<String>(0)?;
            let scopes = [scope_of(ctx, 1)?, scope_of(ctx, 2)?];
            let withdrawn = ctx.get::<Option<bool>>(3)?.unwrap_or(false);
            let mut records = Vec::new();
            for index in 4..ctx.len() {
                records.extend(ctx.get::<Option<String>>(index)?);
            }
            let mut state = lock(&touched);
            if mode == MODE_ROW_PER_TOUCH {
                state.clear();
            }
            for scope in scopes {
                let change = state.touches.entry((kind.clone(), scope)).or_default();
                if withdrawn {
                    change.withdraw(&records);
                }
            }
            Ok(1i64)
        })?;
    }
    let current = Arc::clone(state);
    conn.create_scalar_function("lattice_outbox_current", 0, flags, move |_| {
        Ok(lock(&current).seq)
    })?;
    let bound = Arc::clone(state);
    conn.create_scalar_function("lattice_outbox_bind", 1, flags, move |ctx| {
        let seq = ctx.get::<i64>(0)?;
        lock(&bound).seq = Some(seq);
        Ok(seq)
    })?;
    let effects = Arc::clone(state);
    conn.create_scalar_function("lattice_outbox_effects", 0, flags, move |_| {
        let touches: Vec<GraphTouch> = lock(&effects)
            .touches
            .iter()
            .map(|((kind, scope), change)| GraphTouch {
                kind: kind.clone(),
                scope: scope.clone(),
                visibility_changed: change.withdrawn,
                records: change.records.iter().cloned().collect(),
            })
            .collect();
        encode_effects(&touches)
            .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))
    })?;
    conn.create_scalar_function("lattice_outbox_now", 0, flags, |_| Ok(now_ms()))?;
    conn.create_scalar_function("lattice_writer_mode", 0, flags, move |_| Ok(mode))?;
    Ok(())
}

/// Registers `lattice_touch` and its outbox helpers on a graph writer connection.
///
/// Every transaction on the connection then appends one `graph_outbox` row. Returns `true`
/// when the connection was newly registered and `false` when it already was.
pub fn register_graph_writer_functions(conn: &mut Connection) -> Result<bool, CoreError> {
    if writer_mode(conn) == Some(MODE_ROW_PER_TXN) {
        return Ok(false);
    }
    let state = SharedState::default();
    let committed = Arc::clone(&state);
    conn.commit_hook(Some(move || {
        lock(&committed).clear();
        false
    }))?;
    let rolled_back = Arc::clone(&state);
    conn.rollback_hook(Some(move || lock(&rolled_back).clear()))?;
    install_functions(conn, &state, MODE_ROW_PER_TXN)?;
    Ok(true)
}

/// Registers the writer functions through a shared reference, where commit hooks are unavailable.
///
/// Mutations stay fully recorded, with one `graph_outbox` row per touched record instead of one
/// per transaction. [`register_graph_writer_functions`] upgrades such a connection.
pub fn register_shared_writer_functions(conn: &Connection) -> Result<bool, CoreError> {
    if writer_mode(conn).is_some() {
        return Ok(false);
    }
    install_functions(conn, &SharedState::default(), MODE_ROW_PER_TOUCH)?;
    Ok(true)
}

pub(crate) fn with_writer_functions<T>(
    conn: &Connection,
    work: impl FnOnce(&Connection) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let registered = register_shared_writer_functions(conn)?;
    let outcome = work(conn);
    if registered {
        for (name, arguments) in FUNCTIONS {
            conn.remove_function(name, arguments)?;
        }
    }
    outcome
}

pub(crate) fn object_sql(
    conn: &Connection,
    kind: &str,
    name: &str,
) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = ?1 AND name = ?2",
            [kind, name],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

pub(crate) fn outbox_exists(conn: &Connection) -> Result<bool, CoreError> {
    Ok(object_sql(conn, "table", "graph_outbox")?.is_some())
}

/// Records a graph change that no tracked-table trigger observes, such as a legacy-only edge.
///
/// Does nothing on a store that has no `graph_outbox` yet.
pub fn touch_graph(
    conn: &Connection,
    kind: &str,
    scope: Option<&str>,
    visibility_changed: bool,
) -> Result<(), CoreError> {
    touch(conn, kind, scope, visibility_changed, None)
}

/// The same for a change that hides or shows one record and nothing else.
pub fn touch_record(
    conn: &Connection,
    kind: &str,
    scope: Option<&str>,
    record: &str,
) -> Result<(), CoreError> {
    touch(conn, kind, scope, true, Some(record))
}

fn touch(
    conn: &Connection,
    kind: &str,
    scope: Option<&str>,
    visibility_changed: bool,
    record: Option<&str>,
) -> Result<(), CoreError> {
    if !outbox_exists(conn)? {
        return Ok(());
    }
    with_writer_functions(conn, |conn| {
        conn.query_row(
            "SELECT lattice_touch(?1, ?2, ?2, ?3, ?4, NULL)",
            rusqlite::params![kind, scope, visibility_changed, record],
            |_| Ok(()),
        )?;
        conn.execute(APPEND_SQL, [])?;
        conn.execute(WIDEN_SQL, [])?;
        Ok(())
    })
}

fn scope_expression(table: &str, row: &str) -> String {
    match table {
        "nodes_v2" | "ingestion_provenance" | "entity_do_not_merge" => {
            format!("{row}.workspace_id")
        }
        "edges_v2" => format!("(SELECT workspace_id FROM nodes_v2 WHERE id = {row}.source)"),
        "chunks" | "chunk_parents" => {
            format!("(SELECT workspace_id FROM nodes_v2 WHERE id = {row}.source_node)")
        }
        EMBEDDINGS_TABLE => format!(
            "(SELECT workspace_id FROM nodes_v2 \
             WHERE id = COALESCE(NULLIF({row}.source_node, ''), {row}.item_id))"
        ),
        _ => "NULL".to_string(),
    }
}

/// The statements that record a change of `table`.
///
/// Deleting a node, or an edge or passage whose node stays, is a withdrawal. So is an update of
/// who may see a node. An edge or passage that goes with its node needs no mark of its own: the
/// node's row names the workspace, which can no longer be looked up from the others.
/// A withdrawal also names the nodes it concerns: for an edge, both of its ends.
fn trigger_definitions(table: &str) -> [(String, String); 3] {
    let old = scope_expression(table, "OLD");
    let new = scope_expression(table, "NEW");
    let visibility = if table == "nodes_v2" {
        "OLD.visibility IS NOT NEW.visibility OR OLD.owner_id IS NOT NEW.owner_id \
         OR OLD.workspace_id IS NOT NEW.workspace_id"
    } else {
        "0"
    };
    let withdrawn = match table {
        "nodes_v2" => "1",
        "edges_v2" => "EXISTS(SELECT 1 FROM nodes_v2 WHERE id = OLD.source)",
        "chunks" => "EXISTS(SELECT 1 FROM nodes_v2 WHERE id = OLD.source_node)",
        _ => "0",
    };
    let records = match table {
        "nodes_v2" => ", OLD.id, NULL",
        "edges_v2" => ", OLD.source, OLD.target",
        "chunks" => ", OLD.source_node, NULL",
        _ => "",
    };
    [
        ("ai", "INSERT", new.clone(), new.clone(), "0"),
        ("au", "UPDATE", old.clone(), new, visibility),
        ("ad", "DELETE", old.clone(), old, withdrawn),
    ]
    .map(|(suffix, operation, before, after, changed)| {
        let name = format!("{TOUCH_TRIGGER_PREFIX}{table}_{suffix}");
        let records = if changed == "0" { "" } else { records };
        let sql = format!(
            "CREATE TRIGGER {name} AFTER {operation} ON {table} BEGIN \
             SELECT lattice_touch('{table}', {before}, {after}, {changed}{records}); \
             {APPEND_SQL}; {WIDEN_SQL}; END"
        );
        (name, sql)
    })
}

/// The statements that name a changed source when a document was made from it.
///
/// Any other change costs one lookup in the index over the sources. The table `nodes` is also
/// written by connections without the functions of the writer, so its changes go to a plain table.
fn reference_trigger_definitions(table: &str) -> Vec<(String, String)> {
    let source = match table {
        "nodes" | "nodes_v2" => "id",
        "chunks" => "source_node",
        _ => return Vec::new(),
    };
    let (prefix, changes) = (
        super::references::TOUCH_PREFIX,
        super::references::CHANGES_TABLE,
    );
    [
        ("ai", "INSERT", "NEW"),
        ("au", "UPDATE", "NEW"),
        ("ad", "DELETE", "OLD"),
    ]
    .map(|(suffix, operation, row)| {
        let name = format!("{TOUCH_TRIGGER_PREFIX}reference_{table}_{suffix}");
        let action = if table == "nodes" {
            format!("INSERT OR IGNORE INTO {changes}(source_id) VALUES({row}.{source})")
        } else {
            format!(
                "SELECT lattice_touch('{prefix}' || {row}.{source}, NULL, NULL, 0); \
                 {APPEND_SQL}; {WIDEN_SQL}"
            )
        };
        let sql = format!(
            "CREATE TRIGGER {name} AFTER {operation} ON {table} WHEN EXISTS(\
                 SELECT 1 FROM document_references WHERE source_id = {row}.{source}) BEGIN \
                 {action}; END"
        );
        (name, sql)
    })
    .into()
}

pub(super) fn is_reference_trigger_name(name: &str) -> bool {
    name.strip_prefix(TOUCH_TRIGGER_PREFIX)
        .is_some_and(|rest| rest.starts_with("reference_"))
}

fn definitions(conn: &Connection) -> Result<Vec<(String, String)>, CoreError> {
    let mut found = Vec::new();
    let references = object_sql(conn, "table", super::references::REFERENCES_TABLE)?.is_some();
    for table in ["nodes"].into_iter().chain(TRACKED_TABLES) {
        if object_sql(conn, "table", table)?.is_none() {
            continue;
        }
        if TRACKED_TABLES.contains(&table) {
            found.extend(trigger_definitions(table));
        }
        if references {
            found.extend(reference_trigger_definitions(table));
        }
    }
    Ok(found)
}

/// Reports whether a trigger is exactly one this version installs, by name and by body.
///
/// A check on the name alone would let an imported store carry its own code under a trusted name.
pub fn is_touch_trigger(name: &str, sql: &str) -> bool {
    TRACKED_TABLES
        .into_iter()
        .flat_map(trigger_definitions)
        .chain(
            ["nodes", "nodes_v2", "chunks"]
                .into_iter()
                .flat_map(reference_trigger_definitions),
        )
        .any(|(known, body)| known == name && body == sql)
}

/// Installs or refreshes the `lattice_touch` triggers on every tracked table that exists.
///
/// Does nothing until `graph_outbox` exists. Returns the names of the triggers it wrote.
pub fn install_touch_triggers(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut written = Vec::new();
    if !outbox_exists(conn)? {
        return Ok(written);
    }
    for (name, sql) in definitions(conn)? {
        let current = object_sql(conn, "trigger", &name)?;
        if current.as_deref() == Some(sql.as_str()) {
            continue;
        }
        conn.execute_batch(&format!("DROP TRIGGER IF EXISTS {name}; {sql};"))?;
        written.push(name);
    }
    Ok(written)
}

/// State of the storage seal, as reported by [`inspect_seal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealReport {
    pub outbox_present: bool,
    pub lineage_present: bool,
    pub missing_triggers: Vec<String>,
}

impl SealReport {
    pub fn is_sealed(&self) -> bool {
        self.outbox_present && self.lineage_present && self.missing_triggers.is_empty()
    }
}

/// Reports whether a store carries the outbox, a lineage and every current trigger definition.
pub fn inspect_seal(conn: &Connection) -> Result<SealReport, CoreError> {
    let mut missing_triggers = Vec::new();
    for (name, sql) in definitions(conn)? {
        if object_sql(conn, "trigger", &name)?.as_deref() != Some(sql.as_str()) {
            missing_triggers.push(name);
        }
    }
    Ok(SealReport {
        outbox_present: outbox_exists(conn)?,
        lineage_present: super::outbox::read_lineage(conn)?.is_some(),
        missing_triggers,
    })
}

/// Doctor helper that drops the `lattice_touch` triggers so an offline repair can write directly.
///
/// The next writer bootstrap reinstalls them. Because writes made in between are not recorded,
/// this also regenerates the lineage, which invalidates every earlier fence.
pub fn remove_touch_guards(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let names: Vec<String> = {
        let mut statement = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'trigger' \
             AND substr(name, 1, length(?1)) = ?1 ORDER BY name",
        )?;
        let rows = statement.query_map([TOUCH_TRIGGER_PREFIX], |row| row.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for name in &names {
        conn.execute_batch(&format!("DROP TRIGGER \"{}\"", name.replace('"', "\"\"")))?;
    }
    if !names.is_empty() {
        super::outbox::regenerate_lineage(conn)?;
    }
    Ok(names)
}
