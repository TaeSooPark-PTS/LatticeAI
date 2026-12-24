//! A connection to a broker through the egress process of the application.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    ErrorCode, Host, PackError, PackResult, StreamId, StreamProtocol, StreamRequest,
};

use crate::packet::{self, Message, Packet, Reader};
use crate::policy::Policy;

const KEEP_ALIVE_S: u16 = 30;
const ANSWER: Duration = Duration::from_secs(10);
const LOOK_MS: u128 = 200;
/// Messages that may wait while an answer is expected.
const MAX_WAITING: usize = 10_000;

/// An open connection. It closes when it is dropped.
pub struct Link<'a> {
    host: &'a dyn Host,
    stream: StreamId,
    reader: Reader,
    waiting: VecDeque<Message>,
    last_sent: Instant,
    asked_alive: Option<Instant>,
}

impl Drop for Link<'_> {
    fn drop(&mut self) {
        let _ = self.host.stream_write(self.stream, &packet::DISCONNECT);
        let _ = self.host.stream_close(self.stream);
    }
}

fn silent() -> PackError {
    PackError::new(ErrorCode::TimedOut, "the broker does not answer")
}

impl<'a> Link<'a> {
    /// Connects with a new session that the broker forgets afterwards.
    ///
    /// The packet has no sign-in data. When the policy names a credential, the egress process adds
    /// it on the way.
    pub fn open(host: &'a dyn Host, policy: &Policy, client: &str) -> PackResult<Self> {
        let stream = host.stream_open(&StreamRequest {
            protocol: StreamProtocol::Mqtt,
            address: policy.address.clone(),
            headers: Vec::new(),
            credential: policy.credential.clone(),
        })?;
        let mut link = Self {
            host,
            stream,
            reader: Reader::default(),
            waiting: VecDeque::new(),
            last_sent: Instant::now(),
            asked_alive: None,
        };
        link.write(&packet::connect(client, KEEP_ALIVE_S)?)?;
        match link.answer()? {
            Packet::Connected(0) => Ok(link),
            Packet::Connected(4 | 5) => Err(PackError::denied("the broker refused the sign-in")),
            Packet::Connected(code) => Err(PackError::new(
                ErrorCode::Unavailable,
                format!("the broker refused the connection with code {code}"),
            )),
            _ => Err(out_of_order()),
        }
    }

    /// Subscribes to exact topics. All of them have to be granted.
    pub fn subscribe(&mut self, topics: &[String]) -> PackResult<()> {
        self.write(&packet::subscribe(1, topics)?)?;
        match self.answer()? {
            Packet::Subscribed(1, codes) if codes.len() == topics.len() => {
                match codes.iter().position(|code| *code > 1) {
                    None => Ok(()),
                    Some(place) => Err(PackError::denied(format!(
                        "the broker refused the topic `{}`",
                        topics[place]
                    ))),
                }
            }
            _ => Err(out_of_order()),
        }
    }

    /// Publishes a message once and waits until the broker has it.
    pub fn publish(&mut self, number: u16, topic: &str, payload: &[u8]) -> PackResult<()> {
        self.write(&packet::publish(number, topic, payload)?)?;
        match self.answer() {
            Ok(Packet::Published(given)) if given == number => Ok(()),
            Ok(_) => Err(out_of_order()),
            Err(error) => Err(PackError::new(
                error.code,
                format!(
                    "nobody knows whether the message arrived: {}",
                    error.message
                ),
            )),
        }
    }

    /// The next message, or none when `patience` is over or the run was cancelled.
    pub fn message(&mut self, patience: Duration) -> PackResult<Option<Message>> {
        if let Some(message) = self.waiting.pop_front() {
            return Ok(Some(message));
        }
        match self.packet(patience)? {
            Some(Packet::Message(message)) => Ok(Some(message)),
            Some(_) => Err(out_of_order()),
            None => Ok(None),
        }
    }

    /// Tells the broker that a message is handled.
    pub fn handled(&mut self, message: &Message) -> PackResult<()> {
        match message.number {
            Some(number) => self.write(&packet::received(number)),
            None => Ok(()),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> PackResult<()> {
        self.last_sent = Instant::now();
        self.host.stream_write(self.stream, bytes)
    }

    /// The next packet that is not a message. Messages before it wait.
    fn answer(&mut self) -> PackResult<Packet> {
        let until = Instant::now() + ANSWER;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.packet(left)? {
                Some(Packet::Message(message)) if self.waiting.len() < MAX_WAITING => {
                    self.waiting.push_back(message);
                }
                Some(Packet::Message(_)) => {
                    return Err(PackError::new(
                        ErrorCode::LimitExceeded,
                        "the broker sends messages faster than they are read",
                    ));
                }
                Some(packet) => return Ok(packet),
                None if self.host.cancelled() => {
                    return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
                }
                None => return Err(silent()),
            }
        }
    }

    fn packet(&mut self, patience: Duration) -> PackResult<Option<Packet>> {
        let until = Instant::now() + patience;
        loop {
            match self.reader.take()? {
                Some(Packet::Pong) => {
                    self.asked_alive = None;
                    continue;
                }
                Some(packet) => return Ok(Some(packet)),
                None => {}
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.host.cancelled() {
                return Ok(None);
            }
            if self
                .asked_alive
                .is_some_and(|asked| asked.elapsed() > ANSWER)
            {
                return Err(silent());
            }
            if self.asked_alive.is_none()
                && self.last_sent.elapsed() > Duration::from_secs(u64::from(KEEP_ALIVE_S) / 2)
            {
                self.write(&packet::PING)?;
                self.asked_alive = Some(Instant::now());
            }
            let wait = left.as_millis().clamp(1, LOOK_MS) as u32;
            let bytes = self.host.stream_read(self.stream, 64 * 1024, wait)?;
            self.reader.push(&bytes);
        }
    }
}

fn out_of_order() -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        "the broker answered something that was not asked",
    )
}
