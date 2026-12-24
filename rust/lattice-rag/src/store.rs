use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lattice_base::store::CoreError;
use lattice_graph_store::read::NodeRow;
use lattice_harness_api::{HarnessError, HarnessResult};
use rusqlite::{Connection, ErrorCode, OptionalExtension};

#[derive(Clone)]
pub enum GraphSource {
    Path(PathBuf),
    Shared(Arc<Mutex<Connection>>),
}

impl GraphSource {
    pub fn in_data_dir(data_dir: impl AsRef<Path>) -> Self {
        Self::Path(data_dir.as_ref().join(lattice_base::paths::DB_FILE_NAME))
    }

    pub fn shared(conn: Connection) -> Self {
        Self::Shared(Arc::new(Mutex::new(conn)))
    }

    pub async fn run<T, F>(&self, work: F) -> HarnessResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> HarnessResult<T> + Send + 'static,
    {
        let source = self.clone();
        tokio::task::spawn_blocking(move || match source {
            Self::Path(path) => {
                if !path.is_file() {
                    return Err(HarnessError::not_found(format!(
                        "knowledge graph database {}",
                        path.display()
                    )));
                }
                let conn = lattice_base::store::open_read_only(&path).map_err(core_error)?;
                work(&conn)
            }
            Self::Shared(shared) => {
                let guard = shared
                    .lock()
                    .map_err(|_| HarnessError::internal("knowledge graph connection poisoned"))?;
                work(&guard)
            }
        })
        .await
        .map_err(|error| HarnessError::internal(format!("retrieval worker failed: {error}")))?
    }
}

pub fn core_error(error: CoreError) -> HarnessError {
    match error {
        CoreError::Sqlite(inner) => sqlite_error(inner),
        CoreError::InvalidRequest(detail) => HarnessError::invalid(detail),
        other => HarnessError::Storage {
            detail: other.to_string(),
        },
    }
}

pub fn sqlite_error(error: rusqlite::Error) -> HarnessError {
    let busy = matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    );
    if busy {
        HarnessError::backend("knowledge_graph", error.to_string(), true)
    } else {
        HarnessError::Storage {
            detail: error.to_string(),
        }
    }
}

pub fn node_row(conn: &Connection, id: &str) -> HarnessResult<Option<NodeRow>> {
    conn.query_row(
        "SELECT id, type, title, summary, metadata_json, updated_at FROM nodes WHERE id = ?1",
        [id],
        |row| {
            Ok(NodeRow {
                id: row.get(0)?,
                node_type: row.get(1)?,
                title: row.get(2)?,
                summary: row.get(3)?,
                metadata_json: row.get(4)?,
                updated_at: row.get(5)?,
            })
        },
    )
    .optional()
    .map_err(sqlite_error)
}

pub struct ChunkRow {
    pub source_node: String,
    pub text: String,
    pub metadata_json: Option<String>,
}

pub fn chunk_row(conn: &Connection, id: &str) -> HarnessResult<Option<ChunkRow>> {
    let result = conn
        .query_row(
            "SELECT source_node, text, metadata_json FROM chunks WHERE id = ?1",
            [id],
            |row| {
                Ok(ChunkRow {
                    source_node: row.get(0)?,
                    text: row.get(1)?,
                    metadata_json: row.get(2)?,
                })
            },
        )
        .optional();
    match result {
        Ok(row) => Ok(row),
        Err(rusqlite::Error::SqliteFailure(_, Some(message)))
            if message.contains("no such table") =>
        {
            Ok(None)
        }
        Err(error) => Err(sqlite_error(error)),
    }
}
