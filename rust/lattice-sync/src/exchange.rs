//! One round between two devices: who shares what, with which key, and the edits since last time.
//!
//! The device that calls does all the asking, so a round works the same over a direct connection
//! and through a relay. A page counts as sent or read only once it is stored on the other side, so
//! a connection that breaks costs at most one page and the next round goes on from there.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ledger::{KeyState, Ledger};
use crate::link::{Link, Message};
use crate::seal::Envelope;
use crate::{hex_id, parse_id, Error, Id, Result};

const VERSION: u32 = 1;
const DECLINED: &str = "declined-space";

#[derive(Serialize, Deserialize)]
struct Shared {
    space: String,
    epoch: u64,
    tag: [u8; 8],
}

#[derive(Serialize, Deserialize)]
struct Hello {
    version: u32,
    name: String,
    lineage: String,
    spaces: Vec<Shared>,
}

/// What one round did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub name: String,
    /// The workspaces that both devices share.
    pub spaces: Vec<Id>,
    pub sent: usize,
    pub received: usize,
}

fn hello(ledger: &Ledger, peer: Id, name: &str) -> Result<Hello> {
    ledger.peers()?.authorize(peer)?;
    let spaces = ledger.spaces()?.into_iter();
    let shared = spaces.filter(|space| space.members.contains(&peer));
    Ok(Hello {
        version: VERSION,
        name: name.to_owned(),
        lineage: hex_id(ledger.lineage()),
        spaces: shared
            .map(|space| {
                let KeyState { epoch, tag } = ledger.key_state(space.id)?;
                Ok(Shared {
                    space: hex_id(space.id),
                    epoch,
                    tag,
                })
            })
            .collect::<Result<_>>()?,
    })
}

fn to_value(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| Error::Invalid)
}

fn id_field(message: &Message, name: &str) -> Result<Id> {
    parse_id(message.head[name].as_str().ok_or(Error::Invalid)?)
}

fn number_field(message: &Message, name: &str) -> Result<u64> {
    message.head[name].as_u64().ok_or(Error::Invalid)
}

fn key_part(message: &Message) -> Result<Id> {
    message.body().try_into().map_err(|_| Error::Invalid)
}

fn envelopes(message: &Message) -> Result<Vec<Envelope>> {
    message
        .parts
        .iter()
        .map(|part| Envelope::from_bytes(part))
        .collect()
}

fn key_message(ledger: &Ledger, kind: &str, space: Id) -> Result<Message> {
    let found = ledger.space(space)?;
    let head = json!({
        "space": hex_id(space),
        "name": found.name,
        "epoch": ledger.key_state(space)?.epoch,
    });
    Ok(Message::new(kind, head).with_parts(vec![ledger.space_key(space)?.to_vec()]))
}

fn take_offer(ledger: &Ledger, peer: Id, message: &Message) -> Result<()> {
    let space = id_field(message, "space")?;
    if ledger.noted(DECLINED, space)?.is_some() || ledger.space_for(space, peer).is_ok() {
        return Ok(());
    }
    let name = message.head["name"].as_str().ok_or(Error::Invalid)?;
    let epoch = number_field(message, "epoch")?;
    ledger.offer(peer, space, name, epoch, &key_part(message)?)
}

/// Turns an offer down for good.
pub fn decline(ledger: &Ledger, space: Id) -> Result<()> {
    match ledger.once(DECLINED, space, "") {
        Ok(()) | Err(Error::Replay) => ledger.decline(space),
        Err(error) => Err(error),
    }
}

/// Answers a question of a round. Nothing when the question is about something else.
///
/// It reads and writes the ledger, so call it where blocking is allowed.
pub fn answer(ledger: &Ledger, peer: Id, name: &str, message: &Message) -> Option<Result<Message>> {
    let done = || Ok(Message::new("done", Value::Null));
    Some(match message.kind.as_str() {
        "hello" => {
            hello(ledger, peer, name).and_then(|hello| Ok(Message::new("hello", to_value(&hello)?)))
        }
        "offer" => take_offer(ledger, peer, message).and_then(|()| done()),
        "key-get" => id_field(message, "space")
            .and_then(|space| ledger.space_for(space, peer))
            .and_then(|space| key_message(ledger, "key", space.id)),
        "key-put" => (|| {
            let space = ledger.space_for(id_field(message, "space")?, peer)?;
            let epoch = number_field(message, "epoch")?;
            ledger.adopt_key(space.id, epoch, &key_part(message)?)?;
            done()
        })(),
        "pull" => (|| {
            let space = ledger.space_for(id_field(message, "space")?, peer)?;
            let page = ledger.after(space.id, number_field(message, "after")?, Some(peer))?;
            let parts = page.edits.iter().map(Envelope::to_bytes).collect();
            let head = json!({"last": page.last, "more": page.more});
            Ok(Message::new("page", head).with_parts(parts))
        })(),
        "push" => (|| {
            let space = ledger.space_for(id_field(message, "space")?, peer)?;
            let changed = ledger.receive(space.id, peer, &envelopes(message)?)?;
            Ok(Message::new("done", json!({ "changed": changed })))
        })(),
        _ => return None,
    })
}

/// Runs `work` on the ledger on a thread that may block.
async fn on<T: Send + 'static>(
    ledger: &Arc<Ledger>,
    work: impl FnOnce(&Ledger) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = Arc::clone(ledger);
    tokio::task::spawn_blocking(move || work(&ledger))
        .await
        .map_err(|_| Error::Storage)?
}

/// Sends and fetches everything that is new between this device and the one behind `link`.
pub async fn round(ledger: &Arc<Ledger>, link: &Link, name: &str) -> Result<Report> {
    let peer = link.peer();
    let own_name = name.to_owned();
    let mine = on(ledger, move |ledger| hello(ledger, peer, &own_name)).await?;
    let theirs = link.call(&Message::new("hello", to_value(&mine)?)).await?;
    let theirs: Hello = serde_json::from_value(theirs.head).map_err(|_| Error::Invalid)?;
    if theirs.version != VERSION {
        return Err(Error::Invalid);
    }
    let lineage = parse_id(&theirs.lineage)?;
    let mut report = Report {
        name: theirs.name,
        ..Report::default()
    };
    for shared in &mine.spaces {
        let space = parse_id(&shared.space)?;
        let Some(other) = theirs.spaces.iter().find(|one| one.space == shared.space) else {
            let offer = on(ledger, move |ledger| key_message(ledger, "offer", space)).await?;
            link.call(&offer).await?;
            continue;
        };
        let state = |shared: &Shared| KeyState {
            epoch: shared.epoch,
            tag: shared.tag,
        };
        if state(shared) < state(other) {
            fetch_key(ledger, link, space).await?;
        } else if state(shared) > state(other) {
            let key = on(ledger, move |ledger| key_message(ledger, "key-put", space)).await?;
            link.call(&key).await?;
        }
        let (sent, received) = space_round(ledger, link, space, lineage).await?;
        report.sent += sent;
        report.received += received;
        report.spaces.push(space);
    }
    for other in &theirs.spaces {
        if !mine.spaces.iter().any(|one| one.space == other.space) {
            let question = Message::new("key-get", json!({"space": other.space}));
            let offer = link.call(&question).await?;
            on(ledger, move |ledger| take_offer(ledger, peer, &offer)).await?;
        }
    }
    Ok(report)
}

async fn fetch_key(ledger: &Arc<Ledger>, link: &Link, space: Id) -> Result<()> {
    let question = Message::new("key-get", json!({"space": hex_id(space)}));
    let answer = link.call(&question).await?;
    on(ledger, move |ledger| {
        ledger.adopt_key(space, number_field(&answer, "epoch")?, &key_part(&answer)?)
    })
    .await
}

async fn space_round(
    ledger: &Arc<Ledger>,
    link: &Link,
    space: Id,
    lineage: Id,
) -> Result<(usize, usize)> {
    let peer = link.peer();
    let (mut sent, mut received) = (0, 0);
    let (mut pulled, mut pushed) =
        on(ledger, move |ledger| ledger.cursor(space, peer, lineage)).await?;
    loop {
        let page = on(ledger, move |ledger| {
            // WHY: a device that was revoked during the round gets nothing more.
            ledger.space_for(space, peer)?;
            ledger.after(space, pushed, Some(peer))
        })
        .await?;
        if !page.edits.is_empty() {
            let parts = page.edits.iter().map(Envelope::to_bytes).collect();
            let head = json!({"space": hex_id(space)});
            link.call(&Message::new("push", head).with_parts(parts))
                .await?;
            sent += page.edits.len();
        }
        if page.last != pushed {
            pushed = page.last;
            on(ledger, move |ledger| {
                ledger.set_cursor(space, peer, lineage, (pulled, pushed))
            })
            .await?;
        }
        if !page.more {
            break;
        }
    }
    loop {
        let head = json!({"space": hex_id(space), "after": pulled});
        let page = link.call(&Message::new("pull", head)).await?;
        let last = number_field(&page, "last")?;
        let more = page.head["more"].as_bool().ok_or(Error::Invalid)?;
        let edits = envelopes(&page)?;
        if more && last <= pulled {
            return Err(Error::Invalid);
        }
        received += edits.len();
        pulled = last;
        on(ledger, move |ledger| {
            ledger.space_for(space, peer)?;
            ledger.receive(space, peer, &edits)?;
            ledger.set_cursor(space, peer, lineage, (pulled, pushed))
        })
        .await?;
        if !more {
            return Ok((sent, received));
        }
    }
}
