//! Reads from the last minutes whether a person is concentrating.

use serde::{Deserialize, Serialize};

/// Someone who did nothing for so long has left.
const AWAY: u64 = 10;
/// A gap up to this long still belongs to the same stretch of work.
const GAP: u64 = 3;
/// So long a stretch of steady work is concentration.
const FOCUS: u64 = 15;
/// After concentrated work, so long without a key means that a part is finished.
const PAUSE: u64 = 2;
/// Within so many minutes a person changes the page at most `STEADY` times while concentrating.
const WINDOW: u64 = 5;
const STEADY: u64 = 2;

/// What happened within one minute.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Activity {
    pub minute: u64,
    pub inputs: u64,
    pub switches: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Moment {
    /// Nobody is there to see a card.
    Away,
    Focused,
    /// Steady work that has not lasted long yet. It may be the start of concentration.
    Settling,
    /// The person moves from page to page.
    Between,
    /// Concentrated work has just stopped.
    Pause,
}

impl Moment {
    pub fn is_free(self) -> bool {
        matches!(self, Self::Between | Self::Pause)
    }
}

/// The moment, and for how many minutes the person has worked steadily.
pub fn read(activity: &[Activity], now: u64) -> (Moment, u64) {
    let mut busy: Vec<Activity> = activity
        .iter()
        .filter(|one| one.minute <= now && one.inputs + one.switches > 0)
        .copied()
        .collect();
    busy.sort_by_key(|one| std::cmp::Reverse(one.minute));
    let Some(last) = busy.first().map(|one| one.minute) else {
        return (Moment::Away, 0);
    };
    let idle = now - last;
    if idle >= AWAY {
        return (Moment::Away, 0);
    }
    let switched = |from: u64| -> u64 {
        busy.iter()
            .filter(|one| (from..from + WINDOW).contains(&one.minute))
            .map(|one| one.switches)
            .sum()
    };
    let mut start = last;
    for one in &busy {
        if start - one.minute > GAP || switched(one.minute) > STEADY {
            break;
        }
        start = one.minute;
    }
    if switched(last.saturating_sub(WINDOW - 1)) > STEADY {
        return (Moment::Between, 0);
    }
    let steady = last - start + 1;
    let moment = match (steady >= FOCUS, idle >= PAUSE) {
        (true, true) => Moment::Pause,
        (true, false) => Moment::Focused,
        (false, _) => Moment::Settling,
    };
    (moment, steady)
}
