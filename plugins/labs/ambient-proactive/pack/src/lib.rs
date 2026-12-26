//! Decides when a small card about something that waits may appear, and learns whether it helped.

mod moment;

use std::collections::BTreeMap;

use lattice_pack_sdk::{
    export_pack, input, Bytes, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
    StoreOp,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use moment::{Activity, Moment};

const RECORD: &str = "cards";
const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const DAY_MS: u64 = 24 * HOUR_MS;
/// No more cards than this appear within any hour, whichever window asks.
const MOST_IN_AN_HOUR: usize = 2;
const BETWEEN_CARDS_MS: u64 = 10 * MINUTE_MS;
const SAME_CARD_MS: u64 = DAY_MS;
const TURNED_AWAY_MS: u64 = 7 * DAY_MS;
/// After so many cards of a kind in a row that nobody opened, the kind rests.
const IGNORED_IN_A_ROW: usize = 3;
const REST_MS: u64 = 14 * DAY_MS;
const MEASURED_MS: u64 = 30 * DAY_MS;
const FEWEST_MEASURED: usize = 20;
const TARGET_PERMILLE: usize = 300;

/// The pack.
#[derive(Debug, Default)]
pub struct AmbientProactive;

export_pack!(AmbientProactive);

#[derive(Deserialize)]
struct ConsiderInput {
    activity: Vec<Activity>,
    candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Deserialize)]
struct Candidate {
    id: String,
    kind: String,
}

#[derive(Deserialize)]
struct AnswerInput {
    number: u64,
    opened: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Card {
    number: u64,
    id: String,
    kind: String,
    at_ms: u64,
    opened: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cards {
    /// When the first card ever appeared. The 30 days of the measurement start there.
    since_ms: Option<u64>,
    next: u64,
    cards: Vec<Card>,
}

impl Cards {
    fn read(host: &dyn Host, now_ms: u64) -> PackResult<(Self, u64)> {
        let Some(entry) = host.store_get(RECORD)? else {
            return Ok((Self::default(), 0));
        };
        let mut cards: Self = serde_json::from_slice(&entry.value.0)?;
        cards
            .cards
            .retain(|card| now_ms.saturating_sub(card.at_ms) < MEASURED_MS);
        Ok((cards, entry.version))
    }

    /// Fails with a conflict when another window wrote in the meantime.
    fn write(&self, host: &dyn Host, version: u64) -> PackResult<()> {
        host.store_apply(&[StoreOp::Put {
            key: RECORD.into(),
            value: Bytes(serde_json::to_vec(self)?),
            expected: Some(version),
        }])?;
        Ok(())
    }

    fn budget_left(&self, now_ms: u64) -> bool {
        let age = |card: &&Card| now_ms.saturating_sub(card.at_ms);
        let recent = self.cards.iter().filter(|card| age(card) < HOUR_MS).count();
        recent < MOST_IN_AN_HOUR && !self.cards.iter().any(|card| age(&card) < BETWEEN_CARDS_MS)
    }

    fn may_show(&self, candidate: &Candidate, now_ms: u64) -> bool {
        let seen_lately = self.cards.iter().any(|card| {
            let rest = if card.opened == Some(false) {
                TURNED_AWAY_MS
            } else {
                SAME_CARD_MS
            };
            card.id == candidate.id && now_ms.saturating_sub(card.at_ms) < rest
        });
        !seen_lately && !self.kind_rests(&candidate.kind, now_ms)
    }

    fn kind_rests(&self, kind: &str, now_ms: u64) -> bool {
        let last: Vec<&Card> = self
            .cards
            .iter()
            .rev()
            .filter(|card| card.kind == kind)
            .take(IGNORED_IN_A_ROW)
            .collect();
        last.len() == IGNORED_IN_A_ROW
            && last.iter().all(|card| card.opened != Some(true))
            && now_ms.saturating_sub(last[0].at_ms) < REST_MS
    }

    /// The candidate whose kind was opened most often. A kind without a past counts as one half.
    fn best<'a>(&self, candidates: &'a [Candidate], now_ms: u64) -> Option<&'a Candidate> {
        let mut past: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
        for card in &self.cards {
            let (opened, shown) = past.entry(&card.kind).or_default();
            *shown += 1;
            *opened += u64::from(card.opened == Some(true));
        }
        let worth = |candidate: &Candidate| {
            let (opened, shown) = past
                .get(candidate.kind.as_str())
                .copied()
                .unwrap_or_default();
            (opened + 1) * 1_000 / (shown + 2)
        };
        candidates
            .iter()
            .rev()
            .filter(|candidate| self.may_show(candidate, now_ms))
            .max_by_key(|candidate| worth(candidate))
    }
}

fn answered(
    moment: Moment,
    focus: u64,
    card: Option<&Card>,
    held_back: Option<&str>,
) -> PackResult<Outcome> {
    Ok(Outcome::json(json!({
        "moment": moment,
        "focus_minutes": focus,
        "card": card.map(|card| json!({"number": card.number, "id": card.id, "kind": card.kind})),
        "held_back": held_back,
    })))
}

fn consider(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let asked: ConsiderInput = input(request)?;
    let now_ms = request.now_ms;
    let (moment, focus) = moment::read(&asked.activity, now_ms / MINUTE_MS);
    if !moment.is_free() {
        return answered(moment, focus, None, Some("moment"));
    }
    let (mut cards, version) = Cards::read(host, now_ms)?;
    if !cards.budget_left(now_ms) {
        return answered(moment, focus, None, Some("budget"));
    }
    let Some(best) = cards.best(&asked.candidates, now_ms) else {
        return answered(moment, focus, None, Some("nothing"));
    };
    let card = Card {
        number: cards.next,
        id: best.id.clone(),
        kind: best.kind.clone(),
        at_ms: now_ms,
        opened: None,
    };
    cards.next += 1;
    cards.since_ms.get_or_insert(now_ms);
    cards.cards.push(card.clone());
    match cards.write(host, version) {
        Ok(()) => answered(moment, focus, Some(&card), None),
        Err(error) if error.code == ErrorCode::Conflict => {
            answered(moment, focus, None, Some("other_window"))
        }
        Err(error) => Err(error),
    }
}

fn answer(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let asked: AnswerInput = input(request)?;
    let (mut cards, version) = Cards::read(host, request.now_ms)?;
    let open = cards
        .cards
        .iter_mut()
        .find(|card| card.number == asked.number && card.opened.is_none());
    let Some(card) = open else {
        return Ok(Outcome::json(json!({"kept": false})));
    };
    card.opened = Some(asked.opened);
    cards.write(host, version)?;
    Ok(Outcome::json(json!({"kept": true})))
}

fn acceptance(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let (cards, _) = Cards::read(host, request.now_ms)?;
    let used_ms = cards
        .since_ms
        .map_or(0, |since| request.now_ms.saturating_sub(since));
    let shown = cards.cards.len();
    let count = |what: bool| {
        cards
            .cards
            .iter()
            .filter(|card| card.opened == Some(what))
            .count()
    };
    let opened = count(true);
    let share = (shown > 0).then(|| opened * 1_000 / shown);
    let verdict = match share {
        Some(share) if used_ms >= MEASURED_MS && shown >= FEWEST_MEASURED => {
            if share >= TARGET_PERMILLE {
                "keep"
            } else {
                "remove"
            }
        }
        _ => "measuring",
    };
    Ok(Outcome::json(json!({
        "days": (used_ms / DAY_MS).min(30),
        "shown": shown,
        "opened": opened,
        "turned_away": count(false),
        "opened_permille": share,
        "verdict": verdict,
    })))
}

impl Pack for AmbientProactive {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "consider" => consider(host, request),
            "answer" => answer(host, request),
            "acceptance" => acceptance(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

#[cfg(test)]
mod tests;
