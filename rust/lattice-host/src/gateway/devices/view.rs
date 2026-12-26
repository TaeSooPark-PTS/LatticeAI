//! What an administrator sees about paired devices. It never holds a secret.

use std::sync::Arc;

use lattice_sync::ledger::{Ledger, Space};
use lattice_sync::{hex_id, Id};
use serde_json::{json, Value};

use super::knowledge::Policy;
use super::service::Devices;
use super::settings::{fingerprint, Settings};
use super::{names, Api, Failure};

pub(super) fn settings(settings: &Settings) -> Value {
    json!({
        "enabled": settings.enabled,
        "name": settings.name,
        "address": settings.address,
        "port": settings.port,
        "work_for_others": settings.work_for_others,
        "ask_others": settings.ask_others,
        "files_mb": settings.files_mb,
    })
}

fn device(devices: &Devices, device: &lattice_sync::ledger::Device) -> Value {
    let last = devices.rounds().remove(&device.id).map(|last| {
        json!({
            "at": last.at,
            "ok": last.ok,
            "relayed": last.relayed,
            "sent": last.sent,
            "received": last.received,
            "error": last.error,
        })
    });
    let id = hex_id(device.id);
    json!({
        "relay": devices.settings().relays.get(&id).map(|room| room.url.clone()),
        "id": id,
        "name": device.name,
        "fingerprint": fingerprint(device.id),
        "revoked": device.revoked,
        "paired_at": device.paired_at,
        "seen_at": device.seen_at,
        "last": last,
    })
}

fn share(ledger: &Ledger, space: &Space) -> Api<Value> {
    let (documents, waiting, conflicts) = ledger.tally(space.id)?;
    let members: Vec<String> = space.members.iter().map(|id| hex_id(*id)).collect();
    Ok(json!({
        "id": hex_id(space.id),
        "name": space.name,
        "policy": Policy::of(space),
        "members": members,
        "documents": documents,
        "waiting": waiting,
        "conflicts": conflicts,
    }))
}

/// Everything about devices for one screen. Shares are those of `workspace`.
pub(super) fn overview(devices: &Arc<Devices>, workspace: &str) -> Api<Value> {
    let own = devices.settings();
    let ledger = devices.existing_ledger().map_err(Failure::storage)?;
    let mut seen = json!({
        "settings": settings(&own),
        "reach": devices.describe_reach(),
        "key_store": devices.keys.label(),
        "device": null,
        "pairing": devices.meeting.describe(),
        "devices": [],
        "shares": [],
        "offers": [],
        "runs": [],
        "leaving": [],
        "files_used": 0,
        "work": devices.work.describe(),
    });
    let Some(ledger) = ledger else {
        return Ok(seen);
    };
    let names = names(&ledger)?;
    let known = ledger.devices()?;
    let spaces = ledger.spaces()?;
    let shares: Api<Vec<Value>> = spaces
        .iter()
        .filter(|space| space.workspace == workspace)
        .map(|space| share(&ledger, space))
        .collect();
    let name_of = |id: Id| names.get(&id).cloned().unwrap_or_default();
    let offers = ledger.offers()?.into_iter().map(|offer| {
        json!({"id": hex_id(offer.space), "name": offer.name, "from": name_of(offer.device)})
    });
    let key = ledger.device();
    seen["device"] = json!({"id": hex_id(key), "fingerprint": fingerprint(key)});
    seen["devices"] = known.iter().map(|one| device(devices, one)).collect();
    seen["shares"] = Value::Array(shares?);
    seen["offers"] = offers.collect();
    seen["runs"] = Value::Array(devices.parts.designer.waiting_runs(workspace));
    seen["leaving"] = Value::Array(devices.leaving(&ledger)?);
    seen["files_used"] = json!(devices.files().used()?);
    Ok(seen)
}
