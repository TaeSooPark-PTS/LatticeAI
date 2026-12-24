//! The log of every frame that was sent, and the limit on how many may be sent.

use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};

/// Frames that stay in the log. The oldest one leaves when another comes.
pub const KEPT: u64 = 5_000;
/// Most frames in one minute, over all runs and ports of the workspace.
pub const PER_MINUTE: u32 = 300;

const MINUTE_MS: u64 = 60_000;
const COUNTER: &str = "counter";
const PREFIX: &str = "sent/";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Counter {
    next: u64,
    minute_began_ms: u64,
    in_minute: u32,
}

/// One frame in the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub number: u64,
    pub at_ms: u64,
    pub port: String,
    /// The approval that covered it.
    pub grant: String,
    pub hex: String,
    /// `sending` until the port took all bytes. An entry that stays so may have been sent in part.
    pub state: String,
}

fn key(number: u64) -> String {
    format!("{PREFIX}{number:012}")
}

fn value<T: Serialize>(value: &T) -> PackResult<Bytes> {
    serde_json::to_vec(value)
        .map(Bytes)
        .map_err(|error| PackError::internal(error.to_string()))
}

/// Writes a frame into the log before it is sent. What is not in the log is never sent.
pub fn begin(
    host: &dyn Host,
    now_ms: u64,
    port: &str,
    grant: &str,
    hex: String,
) -> PackResult<Entry> {
    let stored = host.store_get(COUNTER)?;
    let version = stored.as_ref().map_or(0, |entry| entry.version);
    let mut counter: Counter = match &stored {
        Some(entry) => serde_json::from_slice(&entry.value.0)
            .map_err(|_| PackError::internal("the log of sent frames is damaged"))?,
        None => Counter::default(),
    };
    if now_ms.saturating_sub(counter.minute_began_ms) >= MINUTE_MS {
        counter.minute_began_ms = now_ms;
        counter.in_minute = 0;
    }
    if counter.in_minute >= PER_MINUTE {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("at most {PER_MINUTE} frames can be sent in a minute"),
        ));
    }
    let entry = Entry {
        number: counter.next,
        at_ms: now_ms,
        port: port.into(),
        grant: grant.into(),
        hex,
        state: "sending".into(),
    };
    counter.next += 1;
    counter.in_minute += 1;
    let mut changes = vec![
        StoreOp::Put {
            key: COUNTER.into(),
            value: value(&counter)?,
            expected: Some(version),
        },
        StoreOp::Put {
            key: key(entry.number),
            value: value(&entry)?,
            expected: None,
        },
    ];
    if let Some(oldest) = entry.number.checked_sub(KEPT) {
        changes.push(StoreOp::Delete {
            key: key(oldest),
            expected: None,
        });
    }
    host.store_apply(&changes)?;
    Ok(entry)
}

/// Notes how sending ended.
pub fn finish(host: &dyn Host, entry: &mut Entry, state: &str) -> PackResult<()> {
    entry.state = state.into();
    host.store_apply(&[StoreOp::Put {
        key: key(entry.number),
        value: value(entry)?,
        expected: None,
    }])
    .map(|_| ())
}

/// The newest frames first, starting before the number `before`.
pub fn newest(host: &dyn Host, before: Option<u64>, limit: u32) -> PackResult<Vec<Entry>> {
    let next = match host.store_get(COUNTER)? {
        Some(entry) => {
            serde_json::from_slice::<Counter>(&entry.value.0)
                .map_err(|_| PackError::internal("the log of sent frames is damaged"))?
                .next
        }
        None => 0,
    };
    let end = before.map_or(next, |before| before.min(next));
    let start = end.saturating_sub(u64::from(limit));
    let after = start.checked_sub(1).map(key);
    let found = host.store_scan(PREFIX, after.as_deref(), limit)?;
    let mut entries = found
        .iter()
        .map(|entry| {
            serde_json::from_slice::<Entry>(&entry.value.0)
                .map_err(|_| PackError::internal("the log of sent frames is damaged"))
        })
        .collect::<PackResult<Vec<_>>>()?;
    entries.retain(|entry| entry.number < end);
    entries.reverse();
    Ok(entries)
}
