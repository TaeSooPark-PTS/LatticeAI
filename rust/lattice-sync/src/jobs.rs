//! Letting a paired computer do a piece of work, when that is allowed and really faster.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::link::{Link, Message};
use crate::replica::digest;
use crate::{hex_id, parse_id, random, verify, Error, HardwareKey, Id, Peers, Result, Signature};

const LABEL: &[u8] = b"lattice.receipt.v2";
const SAMPLES: usize = 100;
/// The kind of message that carries a job.
pub const JOB: &str = "job";

/// What a job is made of. Only some of it may ever leave this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    Embedding,
    LocalOnly,
    InputGuard,
    Permit,
    Screen,
}

impl Payload {
    fn may_leave(self) -> bool {
        match self {
            Self::Embedding => true,
            Self::LocalOnly | Self::InputGuard | Self::Permit | Self::Screen => false,
        }
    }
}

/// The last durations of one kind of work, in microseconds.
#[derive(Debug, Clone, Default)]
pub struct Latencies(VecDeque<u64>);

impl Latencies {
    pub fn record(&mut self, micros: u64) {
        if self.0.len() == SAMPLES {
            self.0.pop_front();
        }
        self.0.push_back(micros);
    }

    pub fn p95(&self) -> Option<u64> {
        let mut samples: Vec<u64> = self.0.iter().copied().collect();
        samples.sort_unstable();
        let place = (samples.len() * 95).div_ceil(100).checked_sub(1)?;
        samples.get(place).copied()
    }
}

/// The decision about one job.
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    pub payload: Payload,
    /// Whether the owner and the source of the content allow it to go to a paired device.
    pub privacy_allowed: bool,
    pub remote_p95: Option<u64>,
    pub local_p95: Option<u64>,
    /// How much faster the other computer has to be, in microseconds.
    pub margin: u64,
}

impl Plan {
    /// `p95(remote) + margin < p95(local)`, both measured. Without samples the work stays here.
    pub fn worthwhile(&self) -> bool {
        self.privacy_allowed
            && self.payload.may_leave()
            && self
                .remote_p95
                .and_then(|remote| remote.checked_add(self.margin))
                .zip(self.local_p95)
                .is_some_and(|(remote, local)| remote < local)
    }
}

fn statement(job: Id, input: Id, output: Id) -> Vec<u8> {
    [LABEL, &job, &input, &output].concat()
}

/// A signed statement of the computer that did the work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub job: String,
    pub device: String,
    pub input: String,
    pub output: String,
    signature: Vec<u8>,
}

impl Receipt {
    pub fn check(&self, peers: &Peers) -> Result<()> {
        let device = parse_id(&self.device)?;
        peers.authorize(device)?;
        let message = statement(
            parse_id(&self.job)?,
            parse_id(&self.input)?,
            parse_id(&self.output)?,
        );
        let signature = Signature::from_slice(&self.signature).map_err(|_| Error::Invalid)?;
        verify(device, &message, &signature)
    }
}

/// Sends a job and returns its result with a receipt that was checked.
pub async fn delegate(
    link: &Link,
    peers: &Peers,
    kind: &str,
    input: &[u8],
    limit: std::time::Duration,
) -> Result<(Vec<u8>, Receipt)> {
    peers.authorize(link.peer())?;
    let job = random()?;
    let question = Message::new(JOB, json!({"job": hex_id(job), "kind": kind}))
        .with_parts(vec![input.to_vec()]);
    let answer = link.call_within(&question, limit).await?;
    let [signature, output] = answer.parts.as_slice() else {
        return Err(Error::Invalid);
    };
    let receipt = Receipt {
        job: hex_id(job),
        device: hex_id(link.peer()),
        input: hex_id(digest(input)),
        output: hex_id(digest(output)),
        signature: signature.clone(),
    };
    receipt.check(peers)?;
    Ok((output.clone(), receipt))
}

/// Which job a message asks for.
pub fn asked(message: &Message) -> Result<(Id, &str)> {
    let field = |name: &str| message.head[name].as_str().ok_or(Error::Invalid);
    Ok((parse_id(field("job")?)?, field("kind")?))
}

/// Signs the result of a job for the device that asked.
pub fn answer(key: &impl HardwareKey, message: &Message, output: Vec<u8>) -> Result<Message> {
    let (job, _) = asked(message)?;
    let signature = key.sign(&statement(job, digest(message.body()), digest(&output)))?;
    let parts = vec![signature.to_bytes().to_vec(), output];
    Ok(Message::new("result", serde_json::Value::Null).with_parts(parts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKey;

    #[test]
    fn work_goes_out_only_when_it_is_allowed_and_faster() {
        let plan = Plan {
            payload: Payload::Embedding,
            privacy_allowed: true,
            remote_p95: Some(1),
            local_p95: Some(3),
            margin: 1,
        };
        assert!(plan.worthwhile());
        for payload in [
            Payload::LocalOnly,
            Payload::InputGuard,
            Payload::Permit,
            Payload::Screen,
        ] {
            assert!(!Plan { payload, ..plan }.worthwhile(), "{payload:?}");
        }
        for refused in [
            Plan {
                privacy_allowed: false,
                ..plan
            },
            Plan {
                local_p95: Some(2),
                ..plan
            },
            Plan {
                remote_p95: None,
                ..plan
            },
            Plan {
                local_p95: None,
                ..plan
            },
            Plan {
                remote_p95: Some(u64::MAX),
                ..plan
            },
        ] {
            assert!(!refused.worthwhile(), "{refused:?}");
        }
    }

    #[test]
    fn the_95th_percentile_is_of_the_last_hundred() {
        let mut latencies = Latencies::default();
        assert_eq!(latencies.p95(), None);
        for micros in 1..=101 {
            latencies.record(micros);
        }
        assert_eq!(latencies.p95(), Some(96));
    }

    #[test]
    fn a_receipt_holds_for_its_job_its_input_its_output_and_a_trusted_device() {
        let key = DeviceKey::from_secret(&[4; 32]);
        let (job, input, output) = ([1; 32], digest(b"in"), digest(b"out"));
        let receipt = Receipt {
            job: hex_id(job),
            device: hex_id(key.public()),
            input: hex_id(input),
            output: hex_id(output),
            signature: key
                .sign(&statement(job, input, output))
                .unwrap()
                .to_bytes()
                .to_vec(),
        };
        let mut peers = Peers::default();
        assert_eq!(receipt.check(&peers), Err(Error::Denied));
        peers.trusted.insert(key.public());
        assert_eq!(receipt.check(&peers), Ok(()));
        for change in [0, 1, 2] {
            let mut forged = receipt.clone();
            *[&mut forged.job, &mut forged.input, &mut forged.output][change] = hex_id([9; 32]);
            assert_eq!(forged.check(&peers), Err(Error::Invalid));
        }
        peers.revoke(key.public());
        assert_eq!(receipt.check(&peers), Err(Error::Denied));
    }
}
