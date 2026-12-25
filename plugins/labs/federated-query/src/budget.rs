//! What every partner has cost so far.
//!
//! The limit for a table covers all partners together, because they may compare their answers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Milli;

/// No table can lose more than this in its lifetime. With it, somebody who knows everything else
/// guesses in at most 73 of 100 cases whether a person is in the table, instead of 50.
pub const MOST: Milli = 1_000;

/// Spending on one table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub limit: Milli,
    /// By the key of the partner.
    pub spent: BTreeMap<String, Milli>,
}

impl Budget {
    pub fn new(limit: Milli) -> Result<Self, String> {
        if limit == 0 || limit > MOST {
            return Err(format!("a budget is 1 to {MOST} thousandths"));
        }
        Ok(Self {
            limit,
            spent: BTreeMap::new(),
        })
    }

    pub fn total(&self) -> Milli {
        self.spent
            .values()
            .fold(0, |sum, one| sum.saturating_add(*one))
    }

    pub fn left(&self) -> Milli {
        self.limit.saturating_sub(self.total())
    }

    /// Takes the cost of an answer. It has to be saved before the answer is made.
    pub fn spend(&mut self, partner: &str, limit: Milli, cost: Milli) -> Result<(), String> {
        let before = self.spent.get(partner).copied().unwrap_or(0);
        if cost == 0 {
            return Err("an answer costs at least one thousandth".into());
        }
        if before.saturating_add(cost) > limit {
            let left = limit.saturating_sub(before);
            return Err(format!("this partner has {left} thousandths left"));
        }
        if cost > self.left() {
            return Err(format!("this table has {} thousandths left", self.left()));
        }
        self.spent.insert(partner.into(), before + cost);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partners_share_the_limit_of_a_table() -> Result<(), String> {
        let mut budget = Budget::new(500)?;
        budget.spend("a", 300, 200)?;
        assert!(budget.spend("a", 300, 101).is_err());
        assert!(budget.spend("a", 300, 0).is_err());
        assert!(budget.spend("a", 300, Milli::MAX).is_err());
        budget.spend("b", 400, 250)?;
        assert!(budget.spend("c", 400, 51).is_err());
        budget.spend("c", 400, 50)?;
        assert_eq!((budget.total(), budget.left()), (500, 0));
        assert!(Budget::new(0).is_err() && Budget::new(MOST + 1).is_err());
        Ok(())
    }
}
