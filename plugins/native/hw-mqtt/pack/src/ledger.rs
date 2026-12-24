//! Remembers every command that was handed on, so that none is handed on twice.

use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};

use crate::policy::digest;

/// Commands that are remembered. The oldest one is forgotten when another comes.
pub const KEPT: u64 = 50_000;

const COUNTER: &str = "commands";

fn number(bytes: &[u8]) -> PackResult<u64> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| PackError::internal("the list of handled commands is damaged"))
}

/// Notes a command. False means that it was noted before.
///
/// The note is stored before the command goes anywhere. After a crash a command may be lost, but
/// never repeated.
pub fn first_time(host: &dyn Host, address: &str, topic: &str, id: &str) -> PackResult<bool> {
    let key = format!("done/{}", digest(&[address, topic, id]));
    if host.store_get(&key)?.is_some() {
        return Ok(false);
    }
    let counter = host.store_get(COUNTER)?;
    let (next, version) = match &counter {
        Some(entry) => (number(&entry.value.0)?, entry.version),
        None => (0, 0),
    };
    let mut changes = vec![
        StoreOp::Put {
            key: COUNTER.into(),
            value: Bytes((next + 1).to_string().into_bytes()),
            expected: Some(version),
        },
        StoreOp::Put {
            key: key.clone(),
            value: Bytes(next.to_string().into_bytes()),
            expected: Some(0),
        },
    ];
    let place = format!("order/{:05}", next % KEPT);
    if let Some(old) = host.store_get(&place)? {
        let old = String::from_utf8(old.value.0)
            .map_err(|_| PackError::internal("the list of handled commands is damaged"))?;
        changes.push(StoreOp::Delete {
            key: old,
            expected: None,
        });
    }
    changes.push(StoreOp::Put {
        key: place,
        value: Bytes(key.into_bytes()),
        expected: None,
    });
    match host.store_apply(&changes) {
        Ok(_) => Ok(true),
        Err(error) if error.code == ErrorCode::Conflict => Err(PackError::new(
            ErrorCode::Conflict,
            "another run handles commands at the same time",
        )),
        Err(error) => Err(error),
    }
}
