//! Boards of the knowledge canvas, kept per person and workspace.

use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use rusqlite::{params, OptionalExtension, Row, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};

use super::references::{self, ReferenceAsk, MAX_REFERENCES};
use super::spatial::Partition;
use super::GraphWriter;

pub const MAX_BOARD_BYTES: usize = 16 * 1024 * 1024;
const MAX_BOARDS: i64 = 200;
const MAX_NAME_CHARS: usize = 200;

/// One saved board. A list leaves `content` out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub id: String,
    pub name: String,
    pub version: i64,
    pub updated_at: String,
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardSave {
    Saved(Board),
    /// The board changed since the version that the edit started from. Holds the version in
    /// force, or 0 when the board does not exist.
    Conflict(i64),
}

pub(crate) fn ensure_canvas_schema(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch(
        "CREATE TABLE IF NOT EXISTS canvas_boards(
         owner TEXT NOT NULL, workspace TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL,
         version INTEGER NOT NULL CHECK(version > 0), content TEXT NOT NULL,
         updated_at TEXT NOT NULL, PRIMARY KEY(owner, workspace, id));",
    )?;
    Ok(())
}

fn is_board_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Names what a card shows, so that a card with other words is looked at anew.
const REVISION_CHARS: usize = 24;

fn board(row: &Row<'_>) -> rusqlite::Result<Board> {
    Ok(Board {
        id: row.get(0)?,
        name: row.get(1)?,
        version: row.get(2)?,
        updated_at: row.get(3)?,
        content: row.get(4)?,
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Cards {
    cards: Vec<Value>,
}

/// What the cards of a board show from elsewhere. The place is the id of the card on the screen.
fn shown(content: &str) -> Vec<ReferenceAsk> {
    let board: Cards = serde_json::from_str(content).unwrap_or_default();
    let mut found = Vec::new();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    for card in &board.cards {
        let mut ask = ReferenceAsk::default();
        match card["kind"].as_str() {
            Some("node") => {
                ask.source_id = text(&card["nodeId"]);
                ask.place = format!("node:{}", ask.source_id);
                let copied = (text(&card["title"]), text(&card["detail"]));
                let shown = sha256_text(&json!([copied.0, copied.1]).to_string());
                ask.revision = shown.chars().take(REVISION_CHARS).collect();
                ask.copied = Some(copied);
            }
            Some("media") => {
                ask.source_id = text(&card["assetId"]);
                ask.place = format!("media:{}", ask.source_id);
            }
            Some("segment") => {
                let shown = &card["ref"];
                ask.source_id = text(&shown["document_id"]);
                ask.revision = text(&shown["revision"]);
                ask.segment_id = text(&shown["segment_id"]);
                let key = json!([ask.source_id, ask.revision, ask.segment_id]);
                ask.place = format!("segment:{key}");
            }
            _ => {}
        }
        if !ask.source_id.is_empty() {
            found.push(ask);
        }
    }
    found.truncate(MAX_REFERENCES);
    found
}

impl GraphWriter {
    pub fn canvas_boards(&self, owner: &Partition) -> Result<Vec<Board>, CoreError> {
        self.store.with_read_conn(|conn| {
            let mut statement = conn.prepare_cached(
                "SELECT id, name, version, updated_at, NULL FROM canvas_boards \
                 WHERE owner = ?1 AND workspace = ?2 ORDER BY updated_at DESC, id",
            )?;
            let boards = statement.query_map(params![owner.owner, owner.workspace], board)?;
            Ok(boards.collect::<Result<_, _>>()?)
        })
    }

    pub fn canvas_board(&self, owner: &Partition, id: &str) -> Result<Option<Board>, CoreError> {
        self.store.with_read_conn(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT id, name, version, updated_at, content FROM canvas_boards \
                     WHERE owner = ?1 AND workspace = ?2 AND id = ?3",
                )?
                .query_row(params![owner.owner, owner.workspace, id], board)
                .optional()?)
        })
    }

    /// Saves an edit that started from `base_version`, which is 0 for a new board.
    pub fn save_canvas_board(
        &self,
        owner: &Partition,
        id: &str,
        name: &str,
        base_version: i64,
        content: &str,
    ) -> Result<BoardSave, CoreError> {
        let name = name.trim();
        if !is_board_id(id)
            || name.is_empty()
            || name.chars().count() > MAX_NAME_CHARS
            || content.len() > MAX_BOARD_BYTES
        {
            return Err(CoreError::InvalidRequest("invalid canvas board".into()));
        }
        let now = self.clock.now_iso();
        let shown = shown(content);
        self.write_txn(|txn| {
            let current: i64 = txn
                .query_row(
                    "SELECT version FROM canvas_boards \
                     WHERE owner = ?1 AND workspace = ?2 AND id = ?3",
                    params![owner.owner, owner.workspace, id],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if current != base_version {
                return Ok(BoardSave::Conflict(current));
            }
            if current == 0 {
                let boards: i64 = txn.query_row(
                    "SELECT COUNT(*) FROM canvas_boards WHERE owner = ?1 AND workspace = ?2",
                    params![owner.owner, owner.workspace],
                    |row| row.get(0),
                )?;
                if boards >= MAX_BOARDS {
                    return Err(CoreError::InvalidRequest("too many canvas boards".into()));
                }
            }
            let version = current + 1;
            txn.execute(
                "INSERT INTO canvas_boards(owner, workspace, id, name, version, content, updated_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT(owner, workspace, id) DO UPDATE SET name = excluded.name, \
                 version = excluded.version, content = excluded.content, \
                 updated_at = excluded.updated_at",
                params![owner.owner, owner.workspace, id, name, version, content, now],
            )?;
            references::replace(txn, &now, owner, references::CANVAS, id, name, &shown, true)?;
            Ok(BoardSave::Saved(Board {
                id: id.into(),
                name: name.into(),
                version,
                updated_at: now.clone(),
                content: None,
            }))
        })
    }

    pub fn delete_canvas_board(&self, owner: &Partition, id: &str) -> Result<bool, CoreError> {
        self.write_txn(|txn| {
            references::release(txn, owner, references::CANVAS, id)?;
            Ok(txn.execute(
                "DELETE FROM canvas_boards WHERE owner = ?1 AND workspace = ?2 AND id = ?3",
                params![owner.owner, owner.workspace, id],
            )? == 1)
        })
    }
}
