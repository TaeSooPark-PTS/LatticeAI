//! What this device answers to others, and to whom.

use std::sync::Arc;

use lattice_sync::exchange;
use lattice_sync::jobs::JOB;
use lattice_sync::ledger::Ledger;
use lattice_sync::link::{Answer, Handler, Link, Message};
use lattice_sync::relay::{self, Room};
use lattice_sync::{parse_id, Error, HardwareKey, Id, Result};

use super::meeting::{AGREE, MEET};
use super::service::Devices;
use super::settings::RelayRoom;

pub(super) struct Answers {
    pub devices: Arc<Devices>,
    pub ledger: Arc<Ledger>,
}

impl Handler for Answers {
    fn answer<'a>(&'a self, link: &'a Link, message: Message) -> Answer<'a> {
        Box::pin(self.reply(link, message))
    }
}

impl Answers {
    async fn reply(&self, link: &Link, message: Message) -> Result<Message> {
        let devices = &self.devices;
        let peer = link.peer();
        let name = devices.settings().name;
        match message.kind.as_str() {
            MEET => {
                return devices
                    .meeting
                    .met(self.ledger.device(), &name, link, &message)
            }
            AGREE => {
                let answer = devices.meeting.confirmed(&self.ledger, link, &message);
                let answer = answer.await?;
                devices.trust_changed(&self.ledger)?;
                return Ok(answer);
            }
            _ => {}
        }
        // WHY: asked for every message, so that a device that was revoked gets no other answer.
        devices.peers().authorize(peer)?;
        if message.kind == JOB {
            return devices.work_for(&self.ledger, &message).await;
        }
        if message.kind == "hello" {
            devices.settle_and_log().await;
        }
        let (devices, ledger) = (Arc::clone(devices), Arc::clone(&self.ledger));
        tokio::task::spawn_blocking(move || {
            exchange::answer(&ledger, peer, &name, &message)
                .or_else(|| devices.answer_move(&ledger, peer, &message))
                .unwrap_or(Err(Error::Invalid))
        })
        .await
        .map_err(|_| Error::Storage)?
    }
}

/// The address of a relay as an owner types it.
pub(super) fn relay_url(text: &str) -> Result<lattice_egress::Url> {
    let url = lattice_egress::Url::parse(text).map_err(|_| Error::Invalid)?;
    let is_plain = url.scheme() == "https" && url.host_str().is_some() && url.username().is_empty();
    is_plain.then_some(url).ok_or(Error::Invalid)
}

impl RelayRoom {
    /// The room as devices use it, or an error when the owner typed something else.
    pub fn parsed(&self) -> Result<(lattice_egress::Url, Room)> {
        let url = relay_url(&self.url)?;
        let room = Room {
            session: parse_id(&self.session)?,
            token: parse_id(&self.token)?,
        };
        Ok((url, room))
    }
}

impl Devices {
    /// One round through a relay. The device with the lower name asks and the other answers.
    pub(super) async fn meet_at_relay(
        self: &Arc<Self>,
        ledger: &Arc<Ledger>,
        id: Id,
        room: &RelayRoom,
        name: &str,
    ) -> Result<exchange::Report> {
        let (url, room) = room.parsed()?;
        let stream = lattice_egress::proxy::open_relay(&url, None)
            .await
            .map_err(|_| Error::Unreachable)?;
        let link = relay::join(stream, ledger.key(), id, &room).await?;
        if relay::calls(ledger.key().public(), id) {
            let report = exchange::round(ledger, &link, name).await?;
            self.exchange_runs(&link).await?;
            return Ok(report);
        }
        let answers = Answers {
            devices: Arc::clone(self),
            ledger: Arc::clone(ledger),
        };
        // WHY: the end of the stream is how the asking device says that it is done.
        match link.serve(&answers).await {
            Err(Error::Unreachable) | Ok(()) => Ok(exchange::Report::default()),
            Err(error) => Err(error),
        }
    }
}
