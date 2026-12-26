use serde::{Deserialize, Serialize};

use lattice_text::numeric::{ComputedReceipt, Decimal, Rounding};

pub const BREAKPOINT_PLACES: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostModel {
    pub id: String,
    pub label: String,
    pub fixed: Decimal,
    pub per_unit: Decimal,
    pub currency: String,
    pub unit: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assumption {
    pub name: String,
    pub value: Decimal,
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScenarioError {
    UnitMismatch { left: String, right: String },
    CurrencyMismatch { left: String, right: String },
    Overflow,
    NoModels,
}

impl std::fmt::Display for ScenarioError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScenarioError::UnitMismatch { left, right } => {
                write!(formatter, "quantity units differ: {left} vs {right}")
            }
            ScenarioError::CurrencyMismatch { left, right } => {
                write!(formatter, "currencies differ: {left} vs {right}")
            }
            ScenarioError::Overflow => formatter.write_str("the calculation overflowed"),
            ScenarioError::NoModels => formatter.write_str("no cost models were given"),
        }
    }
}

impl std::error::Error for ScenarioError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostLine {
    pub model_id: String,
    pub total: Decimal,
    pub receipt: ComputedReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    pub left: String,
    pub right: String,
    pub quantity: Decimal,
    pub exact: bool,
    pub cheaper_below: String,
    pub cheaper_above: String,
    pub receipt: ComputedReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ranking {
    pub quantity: Decimal,
    pub order: Vec<String>,
    pub lines: Vec<CostLine>,
}

fn compatible(models: &[CostModel]) -> Result<(), ScenarioError> {
    let first = models.first().ok_or(ScenarioError::NoModels)?;
    for model in &models[1..] {
        if !model.unit.trim().eq_ignore_ascii_case(first.unit.trim()) {
            return Err(ScenarioError::UnitMismatch {
                left: first.unit.clone(),
                right: model.unit.clone(),
            });
        }
        if !model
            .currency
            .trim()
            .eq_ignore_ascii_case(first.currency.trim())
        {
            return Err(ScenarioError::CurrencyMismatch {
                left: first.currency.clone(),
                right: model.currency.clone(),
            });
        }
    }
    Ok(())
}

pub fn cost_at(model: &CostModel, quantity: Decimal) -> Result<CostLine, ScenarioError> {
    let variable = model
        .per_unit
        .checked_mul(quantity)
        .ok_or(ScenarioError::Overflow)?;
    let total = model
        .fixed
        .checked_add(variable)
        .ok_or(ScenarioError::Overflow)?;
    Ok(CostLine {
        model_id: model.id.clone(),
        total,
        receipt: ComputedReceipt {
            id: format!("calc:{}:{}", model.id, quantity),
            label: format!("{} total at {} {}", model.label, quantity, model.unit),
            inputs: model.evidence.clone(),
            formula: format!("{} + {} * {}", model.fixed, model.per_unit, quantity),
            result: total,
        },
    })
}

pub fn rank_at(models: &[CostModel], quantity: Decimal) -> Result<Ranking, ScenarioError> {
    compatible(models)?;
    let mut lines = models
        .iter()
        .map(|model| cost_at(model, quantity))
        .collect::<Result<Vec<_>, _>>()?;
    lines.sort_by(|left, right| {
        left.total
            .cmp(&right.total)
            .then_with(|| left.model_id.cmp(&right.model_id))
    });
    Ok(Ranking {
        quantity,
        order: lines.iter().map(|line| line.model_id.clone()).collect(),
        lines,
    })
}

fn pair_breakpoint(
    left: &CostModel,
    right: &CostModel,
) -> Result<Option<Breakpoint>, ScenarioError> {
    let slope = left
        .per_unit
        .checked_sub(right.per_unit)
        .ok_or(ScenarioError::Overflow)?;
    if slope.is_zero() {
        return Ok(None);
    }
    let offset = right
        .fixed
        .checked_sub(left.fixed)
        .ok_or(ScenarioError::Overflow)?;
    let quantity = offset
        .checked_div(slope, BREAKPOINT_PLACES, Rounding::HalfEven)
        .ok_or(ScenarioError::Overflow)?;
    if quantity.is_negative() {
        return Ok(None);
    }
    let exact = quantity
        .checked_mul(slope)
        .map(|product| product == offset)
        .unwrap_or(false);
    let (cheaper_below, cheaper_above) = if left.per_unit > right.per_unit {
        (left.id.clone(), right.id.clone())
    } else {
        (right.id.clone(), left.id.clone())
    };
    let mut inputs = left.evidence.clone();
    inputs.extend(right.evidence.iter().cloned());
    Ok(Some(Breakpoint {
        left: left.id.clone(),
        right: right.id.clone(),
        receipt: ComputedReceipt {
            id: format!("calc:breakpoint:{}:{}", left.id, right.id),
            label: format!("{} and {} cost the same", left.label, right.label),
            inputs,
            formula: format!(
                "({} - {}) / ({} - {})",
                right.fixed, left.fixed, left.per_unit, right.per_unit
            ),
            result: quantity,
        },
        quantity,
        exact,
        cheaper_below,
        cheaper_above,
    }))
}

pub fn breakpoints(models: &[CostModel]) -> Result<Vec<Breakpoint>, ScenarioError> {
    compatible(models)?;
    let mut found = Vec::new();
    for (index, left) in models.iter().enumerate() {
        for right in &models[index + 1..] {
            if let Some(point) = pair_breakpoint(left, right)? {
                found.push(point);
            }
        }
    }
    found.sort_by(|left, right| {
        left.quantity
            .cmp(&right.quantity)
            .then_with(|| left.left.cmp(&right.left))
            .then_with(|| left.right.cmp(&right.right))
    });
    Ok(found)
}

pub fn percent_change(
    before: Decimal,
    after: Decimal,
    places: u32,
) -> Result<Option<Decimal>, ScenarioError> {
    if before.is_zero() {
        return Ok(None);
    }
    let delta = after.checked_sub(before).ok_or(ScenarioError::Overflow)?;
    let ratio = delta
        .checked_div(before, places.saturating_add(2), Rounding::HalfUp)
        .ok_or(ScenarioError::Overflow)?;
    let percent = ratio
        .checked_mul(Decimal::from_int(100))
        .and_then(|value| value.round(places, Rounding::HalfUp))
        .ok_or(ScenarioError::Overflow)?;
    Ok(Some(percent))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, fixed: i64, per_unit: i64) -> CostModel {
        CostModel {
            id: id.into(),
            label: format!("supplier {id}"),
            fixed: Decimal::from_int(fixed),
            per_unit: Decimal::from_int(per_unit),
            currency: "KRW".into(),
            unit: "ea".into(),
            evidence: vec![format!("cell:{id}:fixed"), format!("cell:{id}:unit")],
        }
    }

    #[test]
    fn the_plan_example_breaks_even_at_one_hundred_and_flips_around_it() {
        let models = [model("A", 100_000, 1_000), model("B", 0, 2_000)];
        let points = breakpoints(&models).expect("breakpoints");
        assert_eq!(points.len(), 1);
        let point = &points[0];
        assert_eq!(point.quantity, Decimal::from_int(100));
        assert!(point.exact);
        assert_eq!(point.cheaper_below, "B");
        assert_eq!(point.cheaper_above, "A");
        assert_eq!(point.receipt.inputs.len(), 4);
        let below = rank_at(&models, Decimal::from_int(99)).expect("99");
        assert_eq!(below.order, vec!["B", "A"]);
        assert_eq!(below.lines[0].total, Decimal::from_int(198_000));
        let at = rank_at(&models, Decimal::from_int(100)).expect("100");
        assert_eq!(at.lines[0].total, at.lines[1].total);
        assert_eq!(at.lines[0].total, Decimal::from_int(200_000));
        let above = rank_at(&models, Decimal::from_int(101)).expect("101");
        assert_eq!(above.order, vec!["A", "B"]);
        assert_eq!(above.lines[0].receipt.formula, "100000 + 1000 * 101");
    }

    #[test]
    fn parallel_or_past_breakpoints_are_not_reported_and_inexact_ones_say_so() {
        assert!(breakpoints(&[model("A", 10, 5), model("B", 20, 5)])
            .expect("parallel")
            .is_empty());
        assert!(breakpoints(&[model("A", 10, 5), model("B", 0, 1)])
            .expect("past")
            .is_empty());
        let thirds = breakpoints(&[model("A", 100, 1), model("B", 0, 4)]).expect("thirds");
        assert_eq!(thirds[0].quantity.to_string(), "33.333333");
        assert!(!thirds[0].exact);
    }

    #[test]
    fn mismatched_units_or_currencies_are_withheld_not_computed() {
        let mut other = model("B", 0, 2_000);
        other.unit = "box".into();
        assert!(matches!(
            breakpoints(&[model("A", 1, 1), other.clone()]),
            Err(ScenarioError::UnitMismatch { .. })
        ));
        other.unit = "ea".into();
        other.currency = "USD".into();
        assert!(matches!(
            rank_at(&[model("A", 1, 1), other], Decimal::from_int(1)),
            Err(ScenarioError::CurrencyMismatch { .. })
        ));
        assert!(matches!(breakpoints(&[]), Err(ScenarioError::NoModels)));
    }

    #[test]
    fn percent_change_needs_a_nonzero_base() {
        let up = percent_change(
            Decimal::from_int(1_200_000),
            Decimal::from_int(1_320_000),
            2,
        )
        .expect("calc");
        assert_eq!(up.map(|value| value.to_string()), Some("10".into()));
        assert_eq!(
            percent_change(Decimal::ZERO, Decimal::from_int(5), 2).expect("zero"),
            None
        );
    }
}
