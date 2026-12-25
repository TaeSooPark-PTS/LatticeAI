//! Attacks on the answers, by somebody who has every advantage. They pass only while the noise
//! keeps its promise, and each one is also run without noise to prove that it works at all.

use std::io::Write;

use federated_query::budget::{Budget, MOST};
use federated_query::noise::System;
use federated_query::table::Table;
use federated_query::total::{Measure, Total};

const PEOPLE: usize = 96;

/// Shows a measured figure with `cargo test -- --nocapture`.
fn tell(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn total(measure: Measure) -> Total {
    Total {
        id: "t".into(),
        title: "T".into(),
        person: "who".into(),
        only: None,
        measure,
    }
}

fn people(count: usize) -> Table {
    Table {
        columns: vec!["who".into()],
        rows: (0..count).map(|at| vec![format!("p{at}")]).collect(),
    }
}

/// Best share of right guesses that the promise allows.
fn bound(spent: u32) -> f64 {
    let odds = (f64::from(spent) / 1_000.0).exp();
    odds / (1.0 + odds)
}

/// Guesses whether one person is there, from `answers` numbers that cost all of the budget. The
/// attacker knows everybody else, so only this one person is open.
fn membership(spent: u32, answers: u32, tries: u32) -> Result<f64, String> {
    let count = total(Measure::Count);
    let worlds = [people(40), people(41)];
    let mut right = 0;
    for round in 0..tries {
        let inside = round % 2 == 1;
        let mut sum = 0;
        for _ in 0..answers {
            let figures =
                count.answer(&worlds[usize::from(inside)], spent / answers, &mut System)?;
            // WHY: this is the likelihood ratio of the two worlds, the strongest test there is.
            sum += (figures[0].value - 40).abs() - (figures[0].value - 41).abs();
        }
        let guess = if sum == 0 { round % 4 < 2 } else { sum > 0 };
        right += u32::from(guess == inside);
    }
    Ok(f64::from(right) / f64::from(tries))
}

#[test]
fn nobody_can_tell_whether_a_person_is_there() -> Result<(), String> {
    let tries = 20_000;
    for (spent, answers) in [(500, 1), (500, 10), (MOST, 1), (MOST, 20)] {
        let found = membership(spent, answers, tries)?;
        let slack = 4.0 * (0.25 / f64::from(tries)).sqrt();
        tell(&format!(
            "membership: {spent}/1000 in {answers} answers: {:.1}% right, at most {:.1}%",
            found * 100.0,
            bound(spent) * 100.0
        ));
        assert!(found <= bound(spent) + slack, "{found}");
    }
    let open = membership(1_000_000, 1, 1_000)?;
    assert!(open > 0.99, "the attack does not work: {open}");
    Ok(())
}

/// Small fixed sequence of numbers, so that a failure can be repeated.
struct Mix(u64);

impl Mix {
    fn bit(&mut self) -> bool {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.count_ones() % 2 == 1
    }
}

fn solve(mut rows: Vec<Vec<f64>>) -> Vec<f64> {
    let size = rows.len();
    for at in 0..size {
        let best = (at..size)
            .max_by(|a, b| rows[*a][at].abs().total_cmp(&rows[*b][at].abs()))
            .unwrap_or(at);
        rows.swap(at, best);
        let pivot = rows[at].clone();
        for (number, row) in rows.iter_mut().enumerate() {
            if number != at {
                let factor = row[at] / pivot[at];
                for (cell, other) in row.iter_mut().zip(&pivot) {
                    *cell -= factor * other;
                }
            }
        }
    }
    (0..size).map(|at| rows[at][size] / rows[at][at]).collect()
}

/// Rebuilds a secret bit of everybody from sums over random halves of the people. The owner is
/// careless here and has approved all of these sums.
fn rebuild(questions: usize, cost: u32) -> Result<f64, String> {
    let mut mix = Mix(0x9e37_79b9_7f4a_7c15);
    let secrets: Vec<bool> = (0..PEOPLE).map(|_| mix.bit()).collect();
    let halves: Vec<Vec<bool>> = (0..questions)
        .map(|_| (0..PEOPLE).map(|_| mix.bit()).collect())
        .collect();
    let mut table = people(PEOPLE);
    for (number, half) in halves.iter().enumerate() {
        table.columns.push(format!("half{number}"));
        for (row, (inside, secret)) in table.rows.iter_mut().zip(half.iter().zip(&secrets)) {
            row.push(u32::from(*inside && *secret).to_string());
        }
    }
    let mut equations = vec![vec![0.0; PEOPLE + 1]; PEOPLE];
    for (number, half) in halves.iter().enumerate() {
        let sum = total(Measure::Sum {
            column: format!("half{number}"),
            most: 1,
        });
        let value = sum.answer(&table, cost, &mut System)?[0].value as f64;
        for (at, equation) in equations.iter_mut().enumerate() {
            if half[at] {
                for (cell, inside) in equation.iter_mut().zip(half) {
                    *cell += f64::from(u8::from(*inside));
                }
                equation[PEOPLE] += value;
            }
        }
    }
    let guesses = solve(equations);
    let right = guesses
        .iter()
        .zip(&secrets)
        .filter(|(guess, secret)| (**guess > 0.5) == **secret);
    Ok(right.count() as f64 / PEOPLE as f64)
}

#[test]
fn a_whole_budget_does_not_rebuild_the_table() -> Result<(), String> {
    for (questions, cost) in [(200, 5), (500, 2)] {
        let mut budget = Budget::new(MOST)?;
        for _ in 0..questions {
            budget.spend("partner", MOST, cost)?;
        }
        assert_eq!(budget.left(), 0);
        let rounds = 4;
        let mut found = 0.0;
        for _ in 0..rounds {
            found += rebuild(questions, cost)? / f64::from(rounds);
        }
        let slack = 4.0 * (0.25 / (PEOPLE as f64 * f64::from(rounds))).sqrt();
        tell(&format!(
            "rebuilding: {questions} answers: {:.1}% of the secrets right, guessing gives 50%",
            found * 100.0
        ));
        assert!(found <= 0.5 + slack, "{found}");
    }
    let open = rebuild(200, 1_000_000)?;
    assert!(open > 0.99, "the attack does not work: {open}");
    Ok(())
}
