//! Notes, voice and photos from the owner's phone, without an app store and without a message
//! service in between.
//!
//! The phone keeps a page of this pack. It seals every memo as it is made, so that the phone can
//! no longer read it, and hands the sealed memos over when the owner opens the page on the
//! computer and releases them with a fingerprint, a face or the screen lock. Nothing is ever
//! pushed to the phone.

pub mod delivery;
pub mod device;
pub mod seal;

use lattice_pack_sdk::{
    input, read_all, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request, StoreOp,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::delivery::{enroll, read, split, Head, Kind};
use crate::device::{all, delete, found, put, room, Device, Kept};

const MOST_DELIVERY: u64 = 32 << 20;
const MOST_SHOWN: usize = 4_000;

/// The pack.
#[derive(Debug, Default)]
pub struct MobileCompanion;

#[derive(Deserialize)]
struct Pairing {
    name: String,
}

#[derive(Deserialize)]
struct Chosen {
    device: String,
}

#[derive(Serialize)]
struct Phone<'a> {
    device: &'a str,
    name: &'a str,
    state: &'static str,
    paired_ms: u64,
    last_ms: Option<u64>,
}

#[derive(Serialize)]
struct Received {
    phone: String,
    kind: Kind,
    made_ms: u64,
    file: String,
    /// The start of a note.
    text: Option<String>,
}

#[derive(Serialize)]
struct Refused {
    file: String,
    reason: String,
}

fn shown(device: &Device) -> Phone<'_> {
    let state = match (device.revoked_ms, &device.lock) {
        (Some(_), _) => "revoked",
        (None, Some(_)) => "ready",
        (None, None) => "waiting",
    };
    Phone {
        device: &device.id,
        name: &device.name,
        state,
        paired_ms: device.paired_ms,
        last_ms: device.last_ms,
    }
}

fn phones(kept: &[Kept]) -> Outcome {
    let phones: Vec<_> = kept.iter().map(|kept| shown(&kept.device)).collect();
    Outcome::json(json!({"phones": phones}))
}

fn pair(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: Pairing = input(request)?;
    let name = wanted.name.trim();
    if name.is_empty() {
        return Err(PackError::invalid("name the phone").at("/name"));
    }
    room(&all(host)?)?;
    let (device, code) = Device::new(name, request.now_ms)?;
    let kept = Kept {
        device,
        revision: None,
    };
    host.store_apply(&[put(&kept)?])?;
    let nearby = json!({"box": code.mailbox, "fragment": code.fragment, "label": name});
    Outcome::of(&json!({"nearby": nearby}))
}

fn receive(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let mut devices = all(host)?;
    let mut deliveries = Vec::with_capacity(request.blobs.len());
    let mut refused = Vec::new();
    for blob in &request.blobs {
        let content = read_all(host, blob, MOST_DELIVERY)?;
        match split(&content) {
            Ok((head, rest)) => deliveries.push((&blob.name, head, rest.to_vec())),
            Err(error) => refused.push((&blob.name, error)),
        }
    }
    // WHY: a phone can only be believed after its hello, whatever order the files came in.
    deliveries.sort_by_key(|(_, head, _)| match head {
        Head::Hello { .. } => 0,
        Head::Batch { number, .. } => *number,
    });
    let mut changed = Vec::new();
    let mut memos = Vec::new();
    let most = deliveries.len().max(1);
    for (done, (file, head, rest)) in deliveries.iter().enumerate() {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        host.progress(u32::try_from(done * 1_000 / most).unwrap_or(0), file);
        let read = found(&mut devices, head.device()).and_then(|kept| {
            let device = &mut kept.device;
            let read = match head {
                Head::Hello { .. } => enroll(device, rest, request.now_ms).map(|()| Vec::new()),
                Head::Batch {
                    number,
                    sizes,
                    proof,
                    ..
                } => read(device, *number, sizes, proof, rest, request.now_ms),
            }?;
            Ok((device.id.clone(), device.name.clone(), read))
        });
        match read {
            Ok((id, name, read)) => {
                if !changed.contains(&id) {
                    changed.push(id);
                }
                memos.extend(read.into_iter().map(|memo| (name.clone(), memo)));
            }
            // WHY: memos of a phone whose hello is still outside must stay where they are.
            Err(error) if error.code == ErrorCode::Denied && waits(&mut devices, head) => {
                return Err(error)
            }
            Err(error) => refused.push((file, error)),
        }
    }
    let mut outcome = Outcome::default();
    let mut rows = Vec::with_capacity(memos.len());
    memos.sort_by_key(|(_, memo)| memo.made_ms);
    for (at, (phone, memo)) in memos.into_iter().enumerate() {
        let file = format!("memo-{:03}.{}", at + 1, memo.ending);
        let text = (memo.kind == Kind::Text).then(|| {
            let text = String::from_utf8_lossy(&memo.content);
            text.chars().take(MOST_SHOWN).collect()
        });
        outcome = outcome.with_file(&file, memo.media_type, memo.content);
        rows.push(Received {
            phone,
            kind: memo.kind,
            made_ms: memo.made_ms,
            file,
            text,
        });
    }
    let refused: Vec<_> = refused
        .into_iter()
        .map(|(file, error)| Refused {
            file: file.clone(),
            reason: error.message,
        })
        .collect();
    let operations = devices
        .iter()
        .filter(|kept| changed.contains(&kept.device.id))
        .map(put)
        .collect::<PackResult<Vec<StoreOp>>>()?;
    if !operations.is_empty() {
        host.store_apply(&operations)?;
    }
    outcome.output = json!({"memos": rows, "refused": refused});
    Ok(outcome)
}

fn waits(devices: &mut [Kept], head: &Head) -> bool {
    found(devices, head.device())
        .is_ok_and(|kept| kept.device.lock.is_none() && kept.device.revoked_ms.is_none())
        && matches!(head, Head::Batch { .. })
}

fn change(host: &dyn Host, request: &Request, forget: bool) -> PackResult<Outcome> {
    let chosen: Chosen = input(request)?;
    let mut devices = all(host)?;
    let kept = found(&mut devices, &chosen.device).map_err(|error| error.at("/device"))?;
    if forget {
        host.store_apply(&[delete(kept)])?;
    } else {
        kept.device.revoke(request.now_ms);
        host.store_apply(&[put(kept)?])?;
    }
    Ok(phones(&all(host)?))
}

impl Pack for MobileCompanion {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "pair" => pair(host, request),
            "receive" => receive(host, request),
            "phones" => Ok(phones(&all(host)?)),
            "revoke" => change(host, request, false),
            "forget" => change(host, request, true),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
