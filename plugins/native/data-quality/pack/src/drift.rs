//! How far two distributions are apart.

/// Least share of the earlier rows in a cell. Cells with fewer rows are joined.
const LEAST_CELL: f64 = 0.05;

/// Distances between two columns, with the distance that chance alone explains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drift {
    /// Population stability index: under 0.1 is calm, above 0.2 is a clear change.
    pub psi: f64,
    /// Greatest distance of the cumulative shares, for numbers.
    pub ks: Option<f64>,
    /// Two samples of the same column stay below this index 999 times out of 1,000.
    pub chance: f64,
}

impl Drift {
    /// True when the change is both large enough to matter and too large for chance.
    pub fn is_change(&self, limit: f64) -> bool {
        self.psi >= limit && self.psi > self.chance
    }
}

/// Compares counts of the same cells. In `ordered` cells, neighbors are joined when they are
/// small; in others, all small ones are.
pub fn drift(before: &[u64], after: &[u64], ordered: bool) -> Option<Drift> {
    let (rows, new_rows) = (before.iter().sum::<u64>(), after.iter().sum::<u64>());
    if rows == 0 || new_rows == 0 || before.len() != after.len() {
        return None;
    }
    let least = LEAST_CELL * rows as f64;
    let cells = if ordered {
        neighbors(before, after, least)
    } else {
        largest(before, after, least)
    };
    let count = cells.len() as f64;
    // WHY: half a row in every cell keeps empty cells from making the index infinite.
    let share = |cell: u64, rows: u64| (cell as f64 + 0.5) / (rows as f64 + 0.5 * count);
    let psi = cells
        .iter()
        .map(|(old, new)| {
            let (old, new) = (share(*old, rows), share(*new, new_rows));
            (new - old) * (new / old).ln()
        })
        .sum();
    let ks = ordered.then(|| {
        let (mut old, mut new) = (0, 0);
        before.iter().zip(after).fold(0.0, |most: f64, (a, b)| {
            old += a;
            new += b;
            most.max((old as f64 / rows as f64 - new as f64 / new_rows as f64).abs())
        })
    });
    Some(Drift {
        psi,
        ks,
        chance: chance(cells.len(), rows, new_rows),
    })
}

/// For equal columns, the index times the harmonic size is distributed like chi-squared. This is
/// its 99.9th percentile after Wilson and Hilferty.
fn chance(cells: usize, rows: u64, new_rows: u64) -> f64 {
    let free = cells.saturating_sub(1).max(1) as f64;
    let spread = 2.0 / (9.0 * free);
    let most = free * (1.0 - spread + 3.09 * spread.sqrt()).powi(3);
    most * (1.0 / rows as f64 + 1.0 / new_rows as f64)
}

fn neighbors(before: &[u64], after: &[u64], least: f64) -> Vec<(u64, u64)> {
    let mut cells: Vec<(u64, u64)> = Vec::new();
    let mut open = (0, 0);
    let last = before.len() - 1;
    for (index, (old, new)) in before.iter().zip(after).enumerate() {
        open = (open.0 + old, open.1 + new);
        // WHY: in a cell with old values, new values above all of them would not be seen.
        if open.0 as f64 >= least || index == last {
            cells.push(open);
            open = (0, 0);
        }
    }
    cells
}

fn largest(before: &[u64], after: &[u64], least: f64) -> Vec<(u64, u64)> {
    let mut cells = Vec::new();
    let mut rest = (0, 0);
    for (old, new) in before.iter().zip(after) {
        if *old as f64 >= least {
            cells.push((*old, *new));
        } else {
            rest = (rest.0 + old, rest.1 + new);
        }
    }
    cells.push(rest);
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(before: &[u64], after: &[u64], ordered: bool) -> Drift {
        drift(before, after, ordered).unwrap_or(Drift {
            psi: f64::NAN,
            ks: None,
            chance: 0.0,
        })
    }

    #[test]
    fn matches_a_calculation_by_hand() {
        let calm = found(&[500, 300, 200, 0], &[500, 300, 200, 0], false);
        assert!(calm.psi.abs() < 1e-12);
        // WHY: half and half against 80 and 20 % is 0.3·ln 1.6 + 0.3·ln 2.5 = 0.4159.
        let moved = found(&[50_000, 50_000], &[80_000, 20_000], true);
        assert!((moved.psi - 0.4159).abs() < 1e-3, "{moved:?}");
        assert!(moved.ks.is_some_and(|ks| (ks - 0.3).abs() < 1e-12));
        assert!(moved.is_change(0.2));
    }

    #[test]
    fn a_few_rows_are_no_proof() {
        let few = found(&[5, 5, 0], &[8, 2, 0], true);
        assert!(few.psi > 0.2 && !few.is_change(0.2), "{few:?}");
        assert!(drift(&[0, 0], &[1, 1], true).is_none());
    }
}
