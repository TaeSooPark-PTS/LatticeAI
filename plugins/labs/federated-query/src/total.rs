//! Totals that the owner lets others ask for, and how one is answered.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::noise::{laplace, usual_error, Bits};
use crate::table::Table;
use crate::Milli;

/// What is added up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Measure {
    /// How many people there are.
    Count,
    /// How many people there are in each group. The groups are fixed beforehand, because a new name
    /// in an answer would already tell something. People of other groups are left out.
    Groups { column: String, groups: Vec<String> },
    /// Sum of a whole number, where nobody counts for less than zero or more than `most`.
    Sum { column: String, most: u32 },
}

/// Rows that count. Without a condition all of them do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub column: String,
    pub is: String,
}

/// One total. Whoever asks names its id and can change nothing about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Total {
    pub id: String,
    pub title: String,
    /// Column that says to whom a row belongs. The privacy of these people is what is protected.
    pub person: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Condition>,
    pub measure: Measure,
}

/// One number of an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Figure {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The true number with noise. It can be below zero.
    pub value: i64,
    /// The true number lies this close in 95 of 100 answers.
    pub within: u64,
}

impl Total {
    /// Most that one person can change the exact numbers, added up over all groups.
    pub fn reach(&self) -> u64 {
        match &self.measure {
            Measure::Count | Measure::Groups { .. } => 1,
            Measure::Sum { most, .. } => u64::from(*most),
        }
    }

    /// The numbers without noise. They never leave this library.
    fn exact(&self, table: &Table) -> Result<Vec<(Option<String>, i64)>, String> {
        let person = table.column(&self.person)?;
        let only = match &self.only {
            Some(condition) => Some((table.column(&condition.column)?, condition.is.as_str())),
            None => None,
        };
        let (column, most) = match &self.measure {
            Measure::Count => (None, 0),
            Measure::Groups { column, .. } => (Some(table.column(column)?), 0),
            Measure::Sum { column, most } => (Some(table.column(column)?), i64::from(*most)),
        };
        // WHY: someone with many rows must not count more than once, or the noise is too small.
        let mut people: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for row in &table.rows {
            if only.is_some_and(|(column, is)| row[column].trim() != is) {
                continue;
            }
            let cells = people.entry(row[person].trim()).or_default();
            cells.extend(column.map(|column| row[column].trim()));
        }
        Ok(match &self.measure {
            Measure::Count => vec![(None, people.len() as i64)],
            Measure::Groups { groups, .. } => groups
                .iter()
                .map(|group| {
                    let inside = people.values().filter(|cells| {
                        let first = cells
                            .iter()
                            .find(|cell| groups.iter().any(|one| one == *cell));
                        first == Some(&group.as_str())
                    });
                    (Some(group.clone()), inside.count() as i64)
                })
                .collect(),
            Measure::Sum { .. } => {
                let sums = people.values().map(|cells| {
                    // WHY: a cell that is no number counts as zero, since an error would show that
                    // this person is there.
                    cells
                        .iter()
                        .map(|cell| cell.parse::<i64>().unwrap_or(0).clamp(0, most))
                        .sum::<i64>()
                        .clamp(0, most)
                });
                vec![(None, sums.sum())]
            }
        })
    }

    /// Checks that a table has everything that this total needs.
    pub fn check(&self, table: &Table) -> Result<(), String> {
        match &self.measure {
            Measure::Groups { groups, .. } if groups.is_empty() => {
                return Err("name at least one group".into());
            }
            Measure::Sum { most: 0, .. } => return Err("`most` is at least 1".into()),
            _ => {}
        }
        self.exact(table).map(|_| ())
    }

    /// How far an answer at this cost usually is from the truth.
    pub fn error(&self, cost: Milli) -> u64 {
        usual_error(cost, self.reach() * 1_000)
    }

    /// Answers with noise for a privacy loss of `cost`.
    pub fn answer(
        &self,
        table: &Table,
        cost: Milli,
        bits: &mut dyn Bits,
    ) -> Result<Vec<Figure>, String> {
        let bottom = self.reach() * 1_000;
        self.exact(table)?
            .into_iter()
            .map(|(group, value)| {
                Ok(Figure {
                    group,
                    value: value.saturating_add(laplace(cost, bottom, bits)?),
                    within: usual_error(cost, bottom),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Result<Table, String> {
        Table::parse(
            "who,team,days,site\na,red,3,x\na,red,9,x\nb,blue,-4,x\nc,green,no,y\nd,red,5,y\n",
        )
    }

    fn total(measure: Measure, only: Option<Condition>) -> Total {
        Total {
            id: "t".into(),
            title: "T".into(),
            person: "who".into(),
            only,
            measure,
        }
    }

    fn numbers(total: &Total) -> Result<Vec<i64>, String> {
        let found = total.exact(&table()?)?;
        Ok(found.into_iter().map(|(_, value)| value).collect())
    }

    #[test]
    fn everybody_counts_once_and_within_the_limit() -> Result<(), String> {
        assert_eq!(numbers(&total(Measure::Count, None))?, [4]);
        let site = Condition {
            column: "site".into(),
            is: "x".into(),
        };
        assert_eq!(numbers(&total(Measure::Count, Some(site)))?, [2]);
        let teams = Measure::Groups {
            column: "team".into(),
            groups: vec!["red".into(), "blue".into(), "none".into()],
        };
        assert_eq!(numbers(&total(teams, None))?, [2, 1, 0]);
        let days = Measure::Sum {
            column: "days".into(),
            most: 10,
        };
        assert_eq!(numbers(&total(days, None))?, [15]);
        Ok(())
    }

    #[test]
    fn a_total_that_does_not_fit_the_table_is_refused() -> Result<(), String> {
        let missing = Measure::Sum {
            column: "pay".into(),
            most: 1,
        };
        let empty = Measure::Groups {
            column: "team".into(),
            groups: Vec::new(),
        };
        let zero = Measure::Sum {
            column: "days".into(),
            most: 0,
        };
        for measure in [missing, empty, zero] {
            assert!(total(measure, None).check(&table()?).is_err());
        }
        total(Measure::Count, None).check(&table()?)
    }
}
