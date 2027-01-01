//! Follows the events of a run until it finishes, across broken connections.
//!
//! Events have numbers without gaps. Where one is missing, the whole state is read again.

use std::time::Duration;

use lattice_egress::Method;
use serde_json::Value;

use crate::gateway::{Answer, Gateway, GatewayError};
use crate::sse::Frame;

const LAST: &str = "run_finished";
/// How often in a row a connection may bring nothing new before this gives up.
const TRIES: u32 = 6;
const PAUSE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Event(Value),
    /// The state of the whole run, in place of every event before it.
    Snapshot(Value),
}

pub struct Follow<'a> {
    gateway: &'a Gateway,
    /// The address of the run.
    run: String,
    seq: u64,
    answer: Option<Answer>,
    waiting: std::vec::IntoIter<Frame>,
    tries: u32,
    finished: bool,
}

impl<'a> Follow<'a> {
    /// Goes on after the event with the number `seq`, or begins with the first one after 0.
    pub fn new(gateway: &'a Gateway, run: impl Into<String>, seq: u64) -> Self {
        Self {
            gateway,
            run: run.into(),
            seq,
            answer: None,
            waiting: Vec::new().into_iter(),
            tries: 0,
            finished: false,
        }
    }

    /// The number of the last event, to go on from later.
    pub const fn seq(&self) -> u64 {
        self.seq
    }

    /// What happened next, or nothing once the run is finished.
    pub async fn next(&mut self) -> Result<Option<Step>, GatewayError> {
        loop {
            if self.finished {
                return Ok(None);
            }
            if let Some(frame) = self.waiting.next() {
                if let Some(step) = self.take(&frame).await? {
                    self.tries = 0;
                    return Ok(Some(step));
                }
                continue;
            }
            let arrived = match &mut self.answer {
                Some(answer) => answer.next().await,
                None => {
                    let path = format!("{}/events?after={}", self.run, self.seq);
                    self.answer = Some(self.gateway.watch(&path).await?);
                    continue;
                }
            };
            match arrived {
                Ok(Some(frames)) => self.waiting = frames.into_iter(),
                Ok(None) | Err(GatewayError::Interrupted) => self.again().await?,
                Err(error) => return Err(error),
            }
        }
    }

    async fn again(&mut self) -> Result<(), GatewayError> {
        self.answer = None;
        self.tries += 1;
        if self.tries >= TRIES {
            return Err(GatewayError::Interrupted);
        }
        tokio::time::sleep(PAUSE * 2_u32.pow(self.tries - 1)).await;
        Ok(())
    }

    async fn take(&mut self, frame: &Frame) -> Result<Option<Step>, GatewayError> {
        let event = frame.json();
        let named = frame.id.as_deref().and_then(|id| id.parse().ok());
        let Some(seq) = event["seq"].as_u64().or(named) else {
            return Ok(None);
        };
        if seq <= self.seq {
            return Ok(None);
        }
        if seq == self.seq + 1 {
            self.seq = seq;
            self.finished = frame.event == LAST;
            return Ok(Some(Step::Event(event)));
        }
        let state = self.gateway.send(Method::GET, &self.run, None).await?;
        let seen = state["seq"].as_u64().ok_or(GatewayError::Malformed)?;
        self.seq = self.seq.max(seen);
        self.finished = state["finished"] == true;
        // WHY: the stream that lost an event may lose more, and a new one begins after the state.
        self.answer = None;
        self.waiting = Vec::new().into_iter();
        Ok(Some(Step::Snapshot(state)))
    }
}
