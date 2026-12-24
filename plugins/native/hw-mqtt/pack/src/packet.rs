//! The packets of MQTT 3.1.1 that this pack needs.

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

/// Largest packet that is read.
pub const MAX_PACKET: usize = 1024 * 1024;

/// A message on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub topic: String,
    pub payload: Vec<u8>,
    pub retained: bool,
    /// The broker says that it may have sent this message before.
    pub again: bool,
    /// Number of the packet, which quality 1 has and quality 0 does not.
    pub number: Option<u16>,
}

/// A packet from the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Connected(u8),
    Message(Message),
    Published(u16),
    Subscribed(u16, Vec<u8>),
    Pong,
}

fn broken(what: &str) -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        format!("the broker broke the rules of MQTT: {what}"),
    )
}

fn text(out: &mut Vec<u8>, value: &[u8]) -> PackResult<()> {
    let length = u16::try_from(value.len()).map_err(|_| PackError::invalid("is too long"))?;
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(value);
    Ok(())
}

fn packet(first: u8, body: &[u8]) -> PackResult<Vec<u8>> {
    if body.len() > MAX_PACKET {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "the message is too large",
        ));
    }
    let mut out = vec![first];
    let mut left = body.len();
    loop {
        let part = (left % 128) as u8;
        left /= 128;
        out.push(if left > 0 { part | 0x80 } else { part });
        if left == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    Ok(out)
}

/// Asks for a new session without a memory. Sign-in data is never part of it.
pub fn connect(client: &str, keep_alive_s: u16) -> PackResult<Vec<u8>> {
    let mut body = Vec::new();
    text(&mut body, b"MQTT")?;
    body.extend_from_slice(&[4, 0b10]);
    body.extend_from_slice(&keep_alive_s.to_be_bytes());
    text(&mut body, client.as_bytes())?;
    packet(0x10, &body)
}

/// Asks for topics with quality 1.
pub fn subscribe(number: u16, filters: &[String]) -> PackResult<Vec<u8>> {
    let mut body = number.to_be_bytes().to_vec();
    for filter in filters {
        text(&mut body, filter.as_bytes())?;
        body.push(1);
    }
    packet(0x82, &body)
}

/// Sends a message with quality 1. It is never retained.
pub fn publish(number: u16, topic: &str, payload: &[u8]) -> PackResult<Vec<u8>> {
    let mut body = Vec::new();
    text(&mut body, topic.as_bytes())?;
    body.extend_from_slice(&number.to_be_bytes());
    body.extend_from_slice(payload);
    packet(0x32, &body)
}

/// Tells the broker that a message arrived.
pub fn received(number: u16) -> Vec<u8> {
    let [high, low] = number.to_be_bytes();
    vec![0x40, 2, high, low]
}

pub const PING: [u8; 2] = [0xc0, 0];
pub const DISCONNECT: [u8; 2] = [0xe0, 0];

/// Collects bytes until they are packets.
#[derive(Debug, Default)]
pub struct Reader {
    bytes: Vec<u8>,
}

impl Reader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// The next whole packet, if it has arrived.
    pub fn take(&mut self) -> PackResult<Option<Packet>> {
        let mut length = 0_usize;
        let mut start = 0;
        for place in 0..4 {
            let Some(byte) = self.bytes.get(1 + place) else {
                return Ok(None);
            };
            length |= usize::from(byte & 0x7f) << (7 * place);
            if byte & 0x80 == 0 {
                start = 2 + place;
                break;
            }
        }
        if start == 0 {
            return Err(broken("the length of a packet is wrong"));
        }
        if length > MAX_PACKET {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("the broker sent a packet with more than {MAX_PACKET} bytes"),
            ));
        }
        if self.bytes.len() < start + length {
            return Ok(None);
        }
        let first = self.bytes[0];
        let whole: Vec<u8> = self.bytes.drain(..start + length).collect();
        parse(first, &whole[start..]).map(Some)
    }
}

fn number(body: &[u8]) -> PackResult<u16> {
    match body {
        [high, low, ..] => Ok(u16::from_be_bytes([*high, *low])),
        _ => Err(broken("a packet is cut off")),
    }
}

fn parse(first: u8, body: &[u8]) -> PackResult<Packet> {
    match (first >> 4, body) {
        (2, [_, code]) => Ok(Packet::Connected(*code)),
        (3, _) => message(first, body).map(Packet::Message),
        (4, [_, _]) => number(body).map(Packet::Published),
        (9, [_, _, codes @ ..]) => Ok(Packet::Subscribed(number(body)?, codes.to_vec())),
        (13, []) => Ok(Packet::Pong),
        _ => Err(broken("an unexpected packet")),
    }
}

fn message(first: u8, body: &[u8]) -> PackResult<Message> {
    let length = usize::from(number(body)?);
    let topic = body
        .get(2..2 + length)
        .ok_or_else(|| broken("a topic is cut off"))?;
    let topic = std::str::from_utf8(topic)
        .map_err(|_| broken("a topic is not text"))?
        .to_string();
    if topic.is_empty() || topic.contains(['#', '+', '\0']) {
        return Err(broken("a message has no exact topic"));
    }
    let rest = &body[2 + length..];
    let (number, payload) = match (first >> 1) & 3 {
        0 => (None, rest),
        1 => {
            let number = number(rest)?;
            if number == 0 {
                return Err(broken("a packet has the number 0"));
            }
            (Some(number), &rest[2..])
        }
        _ => return Err(broken("a message has a quality that nobody asked for")),
    };
    Ok(Message {
        topic,
        payload: payload.to_vec(),
        retained: first & 1 == 1,
        again: first & 8 == 8,
        number,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_have_the_bytes_of_the_standard() -> PackResult<()> {
        assert_eq!(
            connect("ab", 60)?,
            [0x10, 14, 0, 4, b'M', b'Q', b'T', b'T', 4, 2, 0, 60, 0, 2, b'a', b'b']
        );
        assert_eq!(
            subscribe(10, &["a/b".into()])?,
            [0x82, 8, 0, 10, 0, 3, b'a', b'/', b'b', 1]
        );
        assert_eq!(publish(7, "a", b"x")?, [0x32, 6, 0, 1, b'a', 0, 7, b'x']);
        assert_eq!(publish(7, "a", &[0; 200])?[..3], [0x32, 0xcd, 1]);
        Ok(())
    }

    #[test]
    fn packets_arrive_in_any_pieces() -> PackResult<()> {
        let sent = [
            publish(7, "집/온도", "23.5".as_bytes())?,
            PING.map(|byte| if byte == 0xc0 { 0xd0 } else { byte })
                .to_vec(),
            publish(8, "a", &[1; 300])?,
        ]
        .concat();
        for size in [1, 2, 7, 1_000] {
            let mut reader = Reader::default();
            let mut found = Vec::new();
            for part in sent.chunks(size) {
                reader.push(part);
                while let Some(packet) = reader.take()? {
                    found.push(packet);
                }
            }
            assert_eq!(found.len(), 3);
            assert_eq!(
                found[0],
                Packet::Message(Message {
                    topic: "집/온도".into(),
                    payload: b"23.5".to_vec(),
                    retained: false,
                    again: false,
                    number: Some(7),
                })
            );
        }
        Ok(())
    }

    #[test]
    fn broken_bytes_are_errors_and_never_panics() {
        for bytes in [
            vec![0x30, 0xff, 0xff, 0xff, 0xff, 1],
            vec![0x30, 0xff, 0xff, 0xff, 0x7f],
            vec![0x30, 1, 0],
            vec![0x30, 3, 0, 9, b'a'],
            vec![0x30, 3, 0, 1, b'#'],
            vec![0x32, 3, 0, 1, b'a'],
            vec![0x32, 5, 0, 1, b'a', 0, 0],
            vec![0x34, 5, 0, 1, b'a', 0, 1],
            vec![0x30, 3, 0, 1, 0xff],
            vec![0x20, 1, 0],
            vec![0x00, 0],
        ] {
            let mut reader = Reader::default();
            reader.push(&bytes);
            assert!(reader.take().is_err(), "{bytes:?}");
        }
        let mut state = 7_u32;
        for _ in 0..20_000 {
            let mut reader = Reader::default();
            let bytes: Vec<u8> = (0..12)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8 & if state & 0x100 == 0 { 0x3f } else { 0xff }
                })
                .collect();
            reader.push(&bytes);
            while let Ok(Some(_)) = reader.take() {}
        }
    }
}
