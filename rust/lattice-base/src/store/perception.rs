//! What the application noticed on this device, for at most a day.
//!
//! This is a database of its own. Nothing in it is part of the graph, no backup or export takes it,
//! and only short texts fit in: there is no place for a picture. A text is gone after its time,
//! also when nobody looks, because every opening, reading and writing deletes what has expired.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::CoreError;

const HOUR_MS: i64 = 3_600_000;
/// Nothing stays longer than this.
pub const LONGEST_HOURS: u8 = 24;
/// Longer texts are cut.
pub const MOST_CHARS: usize = 4_000;
/// A text that stayed away for this long counts as seen again.
const AWAY_MS: i64 = 10 * 60_000;
/// How far the clock may jump back before a text counts as coming from the future.
const CLOCK_SLACK_MS: i64 = 5 * 60_000;
/// The oldest texts go first when there are more.
const MOST_ITEMS: i64 = 5_000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS perceptions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL CHECK (source IN ('screen', 'clipboard', 'terminal', 'browser')),
    kind TEXT NOT NULL CHECK (kind IN ('fact', 'preference', 'text')),
    app TEXT NOT NULL CHECK (length(app) <= 200),
    text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 4000),
    norm TEXT NOT NULL,
    times INTEGER NOT NULL DEFAULT 1,
    proposed INTEGER NOT NULL DEFAULT 0,
    first_ms INTEGER NOT NULL,
    last_ms INTEGER NOT NULL,
    expires_ms INTEGER NOT NULL CHECK (expires_ms - first_ms BETWEEN 1 AND 86400000),
    UNIQUE (source, norm)
) STRICT;
CREATE INDEX IF NOT EXISTS perceptions_expiry ON perceptions(expires_ms);
";

/// Where a text was noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Screen,
    Clipboard,
    Terminal,
    Browser,
}

impl Source {
    pub const ALL: [Self; 4] = [Self::Screen, Self::Clipboard, Self::Terminal, Self::Browser];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Clipboard => "clipboard",
            Self::Terminal => "terminal",
            Self::Browser => "browser",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.as_str() == text)
    }
}

/// What a text seems to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Fact,
    Preference,
    Text,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Text => "text",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "fact" => Self::Fact,
            "preference" => Self::Preference,
            _ => Self::Text,
        }
    }
}

/// One text to keep. The caller has removed secrets before.
#[derive(Debug, Clone, Copy)]
pub struct Noticed<'a> {
    pub source: Source,
    pub kind: Kind,
    pub app: &'a str,
    pub text: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Perception {
    pub id: i64,
    pub source: Source,
    pub kind: Kind,
    pub app: String,
    pub text: String,
    /// How often the text came back after it had been away.
    pub times: u32,
    pub first_ms: i64,
    pub last_ms: i64,
    pub expires_ms: i64,
}

pub struct PerceptionStore {
    conn: Mutex<Connection>,
}

const COLUMNS: &str = "id, source, kind, app, text, times, first_ms, last_ms, expires_ms";

fn read(row: &Row<'_>) -> rusqlite::Result<Perception> {
    let source: String = row.get(1)?;
    let kind: String = row.get(2)?;
    Ok(Perception {
        id: row.get(0)?,
        source: Source::parse(&source).unwrap_or(Source::Screen),
        kind: Kind::parse(&kind),
        app: row.get(3)?,
        text: row.get(4)?,
        times: row.get(5)?,
        first_ms: row.get(6)?,
        last_ms: row.get(7)?,
        expires_ms: row.get(8)?,
    })
}

fn io(error: &std::io::Error) -> CoreError {
    CoreError::Io(error.to_string())
}

fn normal(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn cut(text: &str, most: usize) -> String {
    text.trim().chars().take(most).collect()
}

/// Whether a text carries a picture or another file written as letters.
fn holds_a_file(text: &str) -> bool {
    text.contains(";base64,")
        || text.split_whitespace().any(|word| {
            word.len() >= 512
                && word.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
                })
        })
}

/// Deletes what has expired, and what a clock set back would keep for too long.
fn expire(conn: &Connection, now_ms: i64) -> Result<usize, CoreError> {
    let gone = conn.execute(
        "DELETE FROM perceptions WHERE expires_ms <= ?1 OR first_ms > ?2",
        params![now_ms, now_ms.saturating_add(CLOCK_SLACK_MS)],
    )?;
    if gone > 0 {
        empty_log(conn)?;
    }
    Ok(gone)
}

/// Deleted texts must not stay readable in the write-ahead log.
fn empty_log(conn: &Connection) -> Result<(), CoreError> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

impl PerceptionStore {
    /// Opens the database at `path`, which only this user may read, and deletes what has expired.
    pub fn open(path: &Path, now_ms: i64) -> Result<Self, CoreError> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|e| io(&e))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        drop(options.open(path).map_err(|e| io(&e))?);
        let conn = super::sealed::connect_to_write(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.query_row("PRAGMA secure_delete=ON", [], |_| Ok(()))?;
        conn.execute_batch(SCHEMA)?;
        expire(&conn, now_ms)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a text for `hours`, counted from the first time it was noticed. The same text of the
    /// same source stays one entry. `None` means that there was nothing to keep.
    pub fn note(
        &self,
        noticed: Noticed<'_>,
        hours: u8,
        now_ms: i64,
    ) -> Result<Option<Perception>, CoreError> {
        let text = cut(noticed.text, MOST_CHARS);
        if text.is_empty() || holds_a_file(noticed.text) {
            return Ok(None);
        }
        let hours = i64::from(hours.clamp(1, LONGEST_HOURS));
        let mut conn = self.conn();
        expire(&conn, now_ms)?;
        let txn = conn.transaction()?;
        let kept = txn.query_row(
            &format!(
                "INSERT INTO perceptions(source, kind, app, text, norm, first_ms, last_ms, expires_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)
                 ON CONFLICT(source, norm) DO UPDATE SET
                    times = times + (excluded.last_ms - last_ms >= ?8),
                    last_ms = MAX(last_ms, excluded.last_ms),
                    expires_ms = MIN(expires_ms, first_ms + excluded.expires_ms - excluded.first_ms)
                 RETURNING {COLUMNS}"
            ),
            params![
                noticed.source.as_str(),
                noticed.kind.as_str(),
                cut(noticed.app, 200),
                text,
                normal(&text),
                now_ms,
                now_ms.saturating_add(hours * HOUR_MS),
                AWAY_MS
            ],
            read,
        )?;
        txn.execute(
            "DELETE FROM perceptions WHERE id IN (
                SELECT id FROM perceptions ORDER BY last_ms DESC, id DESC LIMIT -1 OFFSET ?1)",
            params![MOST_ITEMS],
        )?;
        txn.commit()?;
        Ok(Some(kept))
    }

    /// The newest texts that contain every word of `query`.
    pub fn find(
        &self,
        source: Option<Source>,
        query: &str,
        most: usize,
        now_ms: i64,
    ) -> Result<Vec<Perception>, CoreError> {
        let conn = self.conn();
        expire(&conn, now_ms)?;
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut statement = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM perceptions
             WHERE (?1 IS NULL OR source = ?1)
               AND NOT EXISTS (SELECT 1 FROM json_each(?2)
                               WHERE instr(norm, value) = 0 AND instr(lower(app), value) = 0)
             ORDER BY last_ms DESC, id DESC LIMIT ?3"
        ))?;
        let found = statement
            .query_map(
                params![
                    source.map(Source::as_str),
                    serde_json::to_string(&words).unwrap_or_else(|_| "[]".into()),
                    i64::try_from(most).unwrap_or(i64::MAX)
                ],
                read,
            )?
            .collect::<Result<_, _>>()?;
        Ok(found)
    }

    /// How many texts of each source there are now.
    pub fn counts(&self, now_ms: i64) -> Result<Vec<(Source, u32)>, CoreError> {
        let conn = self.conn();
        expire(&conn, now_ms)?;
        let mut statement =
            conn.prepare("SELECT source, COUNT(*) FROM perceptions GROUP BY source")?;
        let mut found = Vec::new();
        for row in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
            let (source, count): (String, u32) = row?;
            found.extend(Source::parse(&source).map(|source| (source, count)));
        }
        Ok(found)
    }

    /// Facts and preferences of `source` that came back often enough and were not proposed yet.
    pub fn repeated(
        &self,
        source: Source,
        least: u32,
        now_ms: i64,
    ) -> Result<Vec<Perception>, CoreError> {
        let conn = self.conn();
        expire(&conn, now_ms)?;
        let mut statement = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM perceptions
             WHERE source = ?1 AND kind <> 'text' AND proposed = 0 AND times >= ?2 ORDER BY id"
        ))?;
        let found = statement
            .query_map(params![source.as_str(), least], read)?
            .collect::<Result<_, _>>()?;
        Ok(found)
    }

    /// Notes that a text was handed to the reviews.
    pub fn proposed(&self, id: i64) -> Result<(), CoreError> {
        self.conn().execute(
            "UPDATE perceptions SET proposed = 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn expire(&self, now_ms: i64) -> Result<usize, CoreError> {
        expire(&self.conn(), now_ms)
    }

    /// Deletes one text and tells whether it was there.
    pub fn forget(&self, id: i64) -> Result<bool, CoreError> {
        let conn = self.conn();
        let gone = conn
            .query_row(
                "DELETE FROM perceptions WHERE id = ?1 RETURNING id",
                params![id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        empty_log(&conn)?;
        Ok(gone.is_some())
    }

    /// Deletes everything of one source, or of all.
    pub fn clear(&self, source: Option<Source>) -> Result<usize, CoreError> {
        let conn = self.conn();
        let gone = conn.execute(
            "DELETE FROM perceptions WHERE ?1 IS NULL OR source = ?1",
            params![source.map(Source::as_str)],
        )?;
        empty_log(&conn)?;
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn screen(text: &str) -> Noticed<'_> {
        Noticed {
            source: Source::Screen,
            kind: Kind::Fact,
            app: "Notes",
            text,
        }
    }

    fn store() -> (tempfile::TempDir, PerceptionStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = PerceptionStore::open(&folder.path().join("p.sqlite"), NOW).unwrap();
        (folder, store)
    }

    fn on_disk(folder: &Path, text: &str) -> bool {
        std::fs::read_dir(folder).unwrap().any(|file| {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        })
    }

    #[test]
    fn a_text_is_gone_from_the_disk_after_its_time() {
        let (folder, store) = store();
        let text = "회의는 매주 화요일이다";
        store.note(screen(text), 200, NOW).unwrap().unwrap();
        let day = 24 * HOUR_MS;
        assert_eq!(
            store.find(None, "화요일", 9, NOW + day - 1).unwrap().len(),
            1
        );
        assert!(on_disk(folder.path(), text));
        assert!(store.find(None, "", 9, NOW + day).unwrap().is_empty());
        assert!(!on_disk(folder.path(), text));

        store.note(screen(text), 1, NOW).unwrap().unwrap();
        drop(store);
        PerceptionStore::open(&folder.path().join("p.sqlite"), NOW + HOUR_MS).unwrap();
        assert!(!on_disk(folder.path(), text));
    }

    #[test]
    fn seeing_a_text_again_never_makes_it_stay_longer() {
        let (_folder, store) = store();
        let first = store.note(screen("a: 1"), 24, NOW).unwrap().unwrap();
        let shorter = store
            .note(screen("A:  1"), 2, NOW + HOUR_MS)
            .unwrap()
            .unwrap();
        assert_eq!((shorter.id, shorter.times), (first.id, 2));
        assert_eq!(shorter.expires_ms, NOW + 2 * HOUR_MS);
        let still = store
            .note(screen("a: 1"), 24, NOW + HOUR_MS + 1)
            .unwrap()
            .unwrap();
        assert_eq!((still.times, still.expires_ms), (2, NOW + 2 * HOUR_MS));
        assert_eq!(
            store.expire(NOW - HOUR_MS).unwrap(),
            1,
            "the clock was set back"
        );
    }

    #[test]
    fn a_text_that_stays_in_view_is_seen_once_and_is_proposed_once() {
        let (_folder, store) = store();
        for minute in 0..60 {
            store
                .note(screen("a: 1"), 24, NOW + minute * 60_000)
                .unwrap();
        }
        let later = |time: i64| NOW + time * 2 * HOUR_MS;
        assert!(store
            .repeated(Source::Screen, 2, later(1))
            .unwrap()
            .is_empty());
        store.note(screen("a: 1"), 24, later(1)).unwrap();
        let found = store.repeated(Source::Screen, 2, later(1)).unwrap();
        assert_eq!(found.len(), 1);
        store.proposed(found[0].id).unwrap();
        store.note(screen("a: 1"), 24, later(2)).unwrap();
        assert!(store
            .repeated(Source::Screen, 2, later(2))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn there_is_no_place_for_a_picture() {
        let (_folder, store) = store();
        let picture = "QUJD".repeat(300);
        for text in ["data:image/png;base64,QUJD", picture.as_str(), "  "] {
            assert!(store.note(screen(text), 24, NOW).unwrap().is_none());
        }
        let long = "가나 ".repeat(5_000);
        let kept = store.note(screen(&long), 24, NOW).unwrap().unwrap();
        assert_eq!(kept.text.chars().count(), MOST_CHARS);
        let conn = store.conn();
        let blob = conn.execute(
            "INSERT INTO perceptions(source, kind, app, text, norm, first_ms, last_ms, expires_ms)
             VALUES ('screen', 'fact', '', x'89504e47', 'n', 1, 1, 2)",
            [],
        );
        assert!(blob.is_err());
        let normal: i64 = conn
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        assert_eq!(normal, 1);
    }

    #[test]
    fn texts_are_found_counted_and_deleted_by_source() {
        let (folder, store) = store();
        store
            .note(screen("번역 계약 금액: 1,250만 원"), 24, NOW)
            .unwrap();
        let copied = Noticed {
            source: Source::Clipboard,
            kind: Kind::Text,
            ..screen("계약 초안")
        };
        let copied = store.note(copied, 24, NOW + 1).unwrap().unwrap();
        assert_eq!(
            store.find(None, "계약", 9, NOW + 2).unwrap()[0].id,
            copied.id
        );
        assert_eq!(store.find(None, "금액 notes", 9, NOW + 2).unwrap().len(), 1);
        assert!(store
            .find(Some(Source::Browser), "계약", 9, NOW + 2)
            .unwrap()
            .is_empty());
        assert_eq!(store.counts(NOW + 2).unwrap().len(), 2);
        assert!(store.forget(copied.id).unwrap());
        assert!(!store.forget(copied.id).unwrap());
        assert_eq!(store.clear(Some(Source::Clipboard)).unwrap(), 0);
        assert_eq!(store.clear(None).unwrap(), 1);
        assert!(!on_disk(folder.path(), "번역 계약"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in std::fs::read_dir(folder.path()).unwrap() {
                let mode = file.unwrap().metadata().unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0, "other users may not read it");
            }
        }
    }
}
