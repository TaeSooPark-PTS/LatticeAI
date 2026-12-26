//! Scores the rows of the word index in parts, so that several readers can share the work.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use lattice_base::store::CoreError;
use lattice_graph_store::node_terms;
use rusqlite::{params, Connection};

use super::{has_other_name, SUMMARY_WEIGHT, TAGS_WEIGHT, TITLE_WEIGHT};

/// Rows of the index in one part, as many as a reader scores before it looks for more to do.
const PART_ROWS: i64 = 12_000;
const MOST_PARTS: i64 = 16;

struct Plan {
    expression: String,
    parts: Vec<(i64, i64)>,
}

#[derive(Default)]
struct Scored {
    rows: Vec<(f64, i64)>,
    parts: usize,
    failed: Vec<usize>,
}

/// The scores of one question, which every thread that has a reader may help to work out.
#[derive(Default)]
pub(super) struct Scores {
    plan: OnceLock<Option<Plan>>,
    next: AtomicUsize,
    scored: Mutex<Scored>,
    finished: Condvar,
}

fn split(first: i64, last: i64) -> Vec<(i64, i64)> {
    let rows = last.saturating_sub(first).saturating_add(1).max(1);
    let count = (rows / PART_ROWS + 1).min(MOST_PARTS);
    let step = rows / count;
    (0..count)
        .map(|part| {
            let from = if part == 0 {
                i64::MIN
            } else {
                first + step * part
            };
            let to = if part + 1 == count {
                i64::MAX
            } else {
                first + step * (part + 1) - 1
            };
            (from, to)
        })
        .collect()
}

fn plan(conn: &Connection, query: &str) -> Option<Plan> {
    if query.is_ascii() && !has_other_name(query) || !node_terms::exists(conn) {
        return None;
    }
    let expression = node_terms::expression(query)?;
    let end = |end: &str| -> Option<i64> {
        let sql = format!("SELECT {end}(doc) FROM node_term_docs");
        conn.query_row(&sql, [], |row| row.get(0)).ok()?
    };
    let parts = split(end("MIN").unwrap_or(0), end("MAX").unwrap_or(0));
    Some(Plan { expression, parts })
}

fn score(conn: &Connection, plan: &Plan, part: usize) -> Result<Vec<(f64, i64)>, CoreError> {
    let (from, to) = plan.parts[part];
    let mut statement = conn.prepare_cached(&format!(
        "SELECT bm25(node_terms, {TITLE_WEIGHT:?}, {TAGS_WEIGHT:?}, {SUMMARY_WEIGHT:?}), rowid \
         FROM node_terms WHERE node_terms MATCH ?1 AND rowid BETWEEN ?2 AND ?3"
    ))?;
    let rows = statement.query_map(params![plan.expression, from, to], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn best_first(rows: &mut [(f64, i64)]) {
    rows.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
}

impl Scores {
    fn lock(&self) -> MutexGuard<'_, Scored> {
        self.scored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Scores parts that nobody has taken yet, until none is left.
    pub(super) fn help(&self, conn: &Connection, query: &str) {
        let Some(plan) = self.plan.get_or_init(|| plan(conn, query)) else {
            return;
        };
        loop {
            let part = self.next.fetch_add(1, Ordering::Relaxed);
            if part >= plan.parts.len() {
                return;
            }
            let result = score(conn, plan, part);
            let mut scored = self.lock();
            match result {
                Ok(rows) => scored.rows.extend(rows),
                Err(_) => scored.failed.push(part),
            }
            scored.parts += 1;
            if scored.parts == plan.parts.len() {
                self.finished.notify_all();
            }
        }
    }

    /// Every matching row with its score, the best first.
    ///
    /// Empty for a question in plain English without a Korean short form, and for a store that
    /// has no word index yet.
    pub(super) fn all(&self, conn: &Connection, query: &str) -> Result<Vec<(f64, i64)>, CoreError> {
        self.help(conn, query);
        let Some(plan) = self.plan.get().and_then(Option::as_ref) else {
            return Ok(Vec::new());
        };
        let mut scored = self.lock();
        while scored.parts < plan.parts.len() {
            scored = self
                .finished
                .wait(scored)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let mut rows = scored.rows.clone();
        let failed = scored.failed.clone();
        drop(scored);
        for part in failed {
            rows.extend(score(conn, plan, part)?);
        }
        best_first(&mut rows);
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUESTION: &str = "예산 회의";

    #[test]
    fn the_parts_cover_every_row_once() {
        for (first, last) in [
            (0, 0),
            (1, 11_999),
            (5, 100_000),
            (1, 10_000_000),
            (-9, 40_000),
        ] {
            let parts = split(first, last);
            assert!(parts.len() <= MOST_PARTS as usize);
            assert_eq!(parts[0].0, i64::MIN);
            assert_eq!(parts[parts.len() - 1].1, i64::MAX);
            for pair in parts.windows(2) {
                assert_eq!(pair[0].1 + 1, pair[1].0);
            }
        }
    }

    fn index(rows: i64) -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("words.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE node_terms USING fts5(title, tags, summary);
             CREATE TABLE node_term_docs(doc INTEGER PRIMARY KEY, node_id TEXT);",
        )
        .unwrap();
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) \
             INSERT INTO node_terms(rowid, title, tags, summary) \
             SELECT i, iif(i % 7 = 0, '예산 회의', '기타'), '', \
                    iif(i % 5 = 0, '회의 ' || i, '예산 예산 ' || (i % 11)) FROM n",
            [rows],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO node_term_docs SELECT rowid, rowid FROM node_terms",
            [],
        )
        .unwrap();
        (dir, conn)
    }

    #[test]
    fn helpers_change_nothing_about_the_scores() {
        let (dir, conn) = index(60_000);
        let whole = Plan {
            expression: node_terms::expression(QUESTION).unwrap(),
            parts: vec![(i64::MIN, i64::MAX)],
        };
        let mut expected = score(&conn, &whole, 0).unwrap();
        best_first(&mut expected);
        assert!(expected.len() > 50_000);
        let shared = Scores::default();
        std::thread::scope(|threads| {
            for _ in 0..2 {
                threads.spawn(|| {
                    let conn = Connection::open(dir.path().join("words.sqlite")).unwrap();
                    shared.help(&conn, QUESTION);
                });
            }
            assert_eq!(shared.all(&conn, QUESTION).unwrap(), expected);
        });
        assert!(shared.next.load(Ordering::Relaxed) > 5);
    }

    #[test]
    fn a_part_that_a_helper_could_not_score_is_scored_by_the_one_who_asks() {
        let (_dir, conn) = index(30_000);
        let expected = Scores::default().all(&conn, QUESTION).unwrap();
        let shared = Scores::default();
        shared.plan.get_or_init(|| plan(&conn, QUESTION));
        shared.help(&Connection::open_in_memory().unwrap(), QUESTION);
        assert_eq!(shared.all(&conn, QUESTION).unwrap(), expected);
    }

    #[test]
    fn a_question_without_words_to_look_up_scores_nothing() {
        let (_dir, conn) = index(10);
        let none = |conn, query| Scores::default().all(conn, query).unwrap().is_empty();
        assert!(none(&conn, "plain words"));
        assert!(none(&Connection::open_in_memory().unwrap(), QUESTION));
    }
}
