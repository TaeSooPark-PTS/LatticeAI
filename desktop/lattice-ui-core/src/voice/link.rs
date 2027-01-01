//! The socket to the speech session of the host.

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::{Error, Message};

use super::Ask;
use crate::gateway::{Gateway, GatewayError, Socket};

const LIVE: &str = "/api/speech/live";
/// The first byte of sound that belongs to a conversation, and not to a meeting.
const TALK: u8 = 0;

/// What the host tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// Sound to play. What is older than the last interruption must not be heard any more.
    Sound {
        epoch: u64,
        samples: Vec<i16>,
    },
    Event(Value),
}

impl Told {
    fn read(message: Message) -> Option<Self> {
        match message {
            Message::Text(text) => serde_json::from_str(&text).ok().map(Self::Event),
            Message::Binary(bytes) => {
                let (epoch, samples) = bytes.split_first_chunk::<8>()?;
                let (pairs, _) = samples.as_chunks::<2>();
                let samples = pairs.iter().map(|pair| i16::from_le_bytes(*pair));
                Some(Self::Sound {
                    epoch: u64::from_le_bytes(*epoch),
                    samples: samples.collect(),
                })
            }
            _ => None,
        }
    }
}

pub struct Link(Socket);

impl Link {
    pub async fn open(gateway: &Gateway) -> Result<Self, GatewayError> {
        gateway.connect(LIVE).await.map(Self)
    }

    pub(super) async fn ask(&mut self, ask: &Ask) -> Result<(), Error> {
        let text = serde_json::to_string(ask).map_err(|error| Error::Io(error.into()))?;
        self.0.send(Message::text(text)).await
    }

    pub(super) async fn sound(&mut self, samples: &[i16]) -> Result<(), Error> {
        let mut bytes = Vec::with_capacity(1 + samples.len() * 2);
        bytes.push(TALK);
        bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        self.0.send(Message::binary(bytes)).await
    }

    /// What the host told next, or nothing once it hung up.
    pub(super) async fn next(&mut self) -> Option<Told> {
        loop {
            let message = self.0.next().await?.ok()?;
            if let Some(told) = Told::read(message) {
                return Some(told);
            }
        }
    }
}
