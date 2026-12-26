//! Which snapshots stay, and whether what is stored is whole.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::{remove_file, Capsule, CapsuleError, Kind, Progress, Result, Summary, Watch};
use crate::Id;

const DAY: i64 = 86_400;

/// How many of the daily snapshots stay. Those that a person asked for stay until they are deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    pub days: usize,
    pub weeks: usize,
    pub months: usize,
    /// Snapshots from before a restore.
    pub before_restore: usize,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            days: 7,
            weeks: 4,
            months: 12,
            before_restore: 3,
        }
    }
}

/// What a clean-up did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub deleted: Vec<String>,
    pub freed_bytes: u64,
}

/// What a check of everything that is stored found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    pub snapshots: usize,
    pub pieces: u64,
    pub damaged_pieces: u64,
    /// The snapshots that can no longer be restored as a whole.
    pub damaged_snapshots: Vec<String>,
}

impl Checked {
    pub fn is_whole(&self) -> bool {
        self.damaged_pieces == 0 && self.damaged_snapshots.is_empty()
    }
}

fn month_of(day: i64) -> (i64, u32) {
    let (year, month, _) = lattice_base::pytime::civil_from_days(day);
    (year, month)
}

impl Retention {
    /// The snapshots to delete. Of each day, week and month the newest one stands for it.
    fn outdated(self, all: &[Summary]) -> Vec<String> {
        let mut stay: BTreeSet<&str> = BTreeSet::new();
        let daily: Vec<&Summary> = all.iter().filter(|one| one.kind == Kind::Daily).collect();
        let mut choose = |span: &dyn Fn(i64) -> (i64, u32), count: usize| {
            let mut newest: BTreeMap<(i64, u32), &Summary> = BTreeMap::new();
            for one in &daily {
                let of = span(one.unix.div_euclid(DAY));
                let known = newest.entry(of).or_insert(one);
                if known.unix < one.unix {
                    *known = one;
                }
            }
            stay.extend(newest.values().rev().take(count).map(|one| one.id.as_str()));
        };
        choose(&|day| (day, 0), self.days);
        choose(&|day| ((day + 3).div_euclid(7), 0), self.weeks);
        choose(&|day| month_of(day), self.months);
        let mut before: Vec<&Summary> = all
            .iter()
            .filter(|one| one.kind == Kind::BeforeRestore)
            .collect();
        before.sort_by_key(|one| std::cmp::Reverse(one.unix));
        stay.extend(
            before
                .iter()
                .take(self.before_restore)
                .map(|one| one.id.as_str()),
        );
        all.iter()
            .filter(|one| one.kind != Kind::Manual && !stay.contains(one.id.as_str()))
            .map(|one| one.id.clone())
            .collect()
    }
}

impl Capsule {
    /// Deletes the snapshots `ids` and every piece that no other snapshot needs.
    pub fn delete(&mut self, ids: &[String]) -> Result<Kept> {
        for id in ids {
            self.snapshot(id).map(|_| ()).or_else(|error| match error {
                CapsuleError::Damaged(_) => Ok(()),
                other => Err(other),
            })?;
        }
        let before = self.stored_bytes()?;
        for id in ids {
            remove_file(&self.snapshot_path(id))?;
        }
        let mut live: HashSet<Id> = HashSet::new();
        for (id, snapshot) in self.all()? {
            // WHY: without its lists nobody can tell what a damaged snapshot still needs.
            let snapshot = snapshot.map_err(|error| {
                CapsuleError::Damaged(format!("nothing was cleaned up, because {id}: {error}"))
            })?;
            let mut pieces = self.pieces();
            for entry in &snapshot.entries {
                let (content, lists) = self.names_in(entry, &mut pieces)?;
                live.extend(content);
                live.extend(lists);
            }
        }
        self.index
            .retain(&self.folder, &self.key, |id| live.contains(id))?;
        Ok(Kept {
            deleted: ids.to_vec(),
            freed_bytes: before.saturating_sub(self.stored_bytes()?),
        })
    }

    /// Deletes the snapshots that `rule` does not keep.
    pub fn thin(&mut self, rule: Retention) -> Result<Kept> {
        let outdated = rule.outdated(&self.snapshots()?);
        if outdated.is_empty() {
            return Ok(Kept::default());
        }
        self.delete(&outdated)
    }

    /// Opens every piece and compares it with its name, then looks for the pieces of every
    /// snapshot.
    pub fn check(&self, watch: Watch<'_>) -> Result<Checked> {
        let mut progress = Progress {
            done: 0,
            total: self.stored_bytes()?,
        };
        let (walked, whole) = self
            .index
            .verify(&self.folder, &self.key, &self.names, |bytes| {
                progress.done += bytes;
                if watch(progress) {
                    Ok(())
                } else {
                    Err(CapsuleError::Stopped)
                }
            })?;
        let all = self.all()?;
        let mut checked = Checked {
            snapshots: all.len(),
            pieces: walked.pieces,
            damaged_pieces: walked.damaged,
            damaged_snapshots: Vec::new(),
        };
        for (id, snapshot) in all {
            let mut pieces = self.pieces();
            let complete = snapshot.is_ok_and(|snapshot| {
                snapshot.entries.iter().all(|entry| {
                    self.names_in(entry, &mut pieces)
                        .is_ok_and(|(content, _)| content.iter().all(|id| whole.contains(id)))
                })
            });
            if !complete {
                checked.damaged_snapshots.push(id);
            }
        }
        Ok(checked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: i64, kind: Kind) -> Summary {
        Summary {
            id: format!("{day}-{kind:?}"),
            kind,
            taken_at: String::new(),
            unix: day * DAY + 100,
            note: String::new(),
            databases: 0,
            files: 0,
            bytes: 0,
            new_bytes: 0,
        }
    }

    #[test]
    fn a_year_of_days_keeps_days_weeks_and_months() {
        let mut all: Vec<Summary> = (0..400).map(|day| at(day, Kind::Daily)).collect();
        all.push(at(3, Kind::Manual));
        all.extend((0..5).map(|day| at(day, Kind::BeforeRestore)));
        let gone: BTreeSet<String> = Retention::default().outdated(&all).into_iter().collect();
        let left: Vec<&Summary> = all.iter().filter(|one| !gone.contains(&one.id)).collect();
        let daily = |one: &&&Summary| one.kind == Kind::Daily;
        let days = left.iter().filter(daily).count();
        assert_eq!(
            days,
            7 + 2 + 10,
            "the newest week and two months are among the days"
        );
        assert!((393..400).all(|day| !gone.contains(&at(day, Kind::Daily).id)));
        assert!(!gone.contains("3-Manual"));
        assert!(gone.contains("1-BeforeRestore") && !gone.contains("2-BeforeRestore"));
        let again: Vec<Summary> = left.into_iter().cloned().collect();
        assert!(Retention::default().outdated(&again).is_empty());
    }
}
