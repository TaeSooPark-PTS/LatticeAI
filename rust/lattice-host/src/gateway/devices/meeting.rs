//! Two devices that meet for the first time, and the people who compare six digits.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lattice_sync::ledger::Ledger;
use lattice_sync::link::{Door, Link, Message};
use lattice_sync::pairing::{Pairing, PairingCode, CODE_LIFE_SECONDS};
use lattice_sync::{Error, Id, Result, Signature};
use serde_json::{json, Value};
use tokio::sync::watch;

pub const MEET: &str = "pair";
pub const AGREE: &str = "pair-agree";
const WRONG_CODES: u8 = 5;
const MOST_NAME: usize = 60;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The other device while nobody has confirmed it yet.
#[derive(Clone)]
struct Met {
    pairing: Pairing,
    name: String,
    address: Option<SocketAddr>,
    /// Only on the device where the code was entered.
    link: Option<Arc<Link>>,
    until: u64,
    agreed: bool,
}

#[derive(Default)]
enum Stage {
    #[default]
    Nobody,
    Code {
        code: PairingCode,
        wrong: u8,
    },
    Compare(Met),
    Paired {
        name: String,
    },
    Failed {
        reason: &'static str,
    },
}

/// The one pairing that can go on at a time.
pub struct Meeting {
    stage: Mutex<Stage>,
    moved: watch::Sender<u64>,
}

impl Default for Meeting {
    fn default() -> Self {
        Self {
            stage: Mutex::default(),
            moved: watch::Sender::new(0),
        }
    }
}

fn clean(name: &Value) -> String {
    let name = name.as_str().unwrap_or_default();
    let visible = name.chars().filter(|sign| !sign.is_control());
    visible.take(MOST_NAME).collect()
}

fn signature(message: &Message) -> Result<Signature> {
    Signature::from_slice(message.body()).map_err(|_| Error::Invalid)
}

impl Meeting {
    /// The stage now. One that nobody finished in time is over.
    fn stage(&self) -> MutexGuard<'_, Stage> {
        let mut stage = self.stage.lock().unwrap_or_else(|held| held.into_inner());
        let over = match &*stage {
            Stage::Code { code, .. } => now() >= code.expires,
            Stage::Compare(met) => now() >= met.until,
            Stage::Nobody | Stage::Paired { .. } | Stage::Failed { .. } => false,
        };
        if over {
            *stage = Stage::Failed { reason: "expired" };
        }
        stage
    }

    fn move_to(&self, next: Stage) {
        *self.stage() = next;
        self.moved.send_modify(|count| *count += 1);
    }

    /// Whether a device that is not known may connect now.
    pub fn is_open(&self) -> bool {
        matches!(&*self.stage(), Stage::Code { .. } | Stage::Compare(_))
    }

    pub fn describe(&self) -> Value {
        let left = |until: u64| until.saturating_sub(now());
        match &*self.stage() {
            Stage::Nobody => json!({"stage": "none"}),
            Stage::Code { code, .. } => {
                let text = code.text();
                json!({
                    "stage": "code",
                    "qr": picture(&text),
                    "code": text,
                    "seconds": left(code.expires),
                })
            }
            Stage::Compare(met) => json!({
                "stage": if met.agreed { "waiting" } else { "compare" },
                "digits": met.pairing.sas(),
                "name": met.name,
                "seconds": left(met.until),
            }),
            Stage::Paired { name } => json!({"stage": "paired", "name": name}),
            Stage::Failed { reason } => json!({"stage": "failed", "reason": reason}),
        }
    }

    /// Shows a code that lets one device ask to be paired.
    pub fn invite(&self, device: Id, addresses: &[SocketAddr]) -> Result<()> {
        let code = PairingCode::fresh(device, addresses, now())?;
        self.move_to(Stage::Code { code, wrong: 0 });
        Ok(())
    }

    pub fn cancel(&self) {
        if let Stage::Compare(Met {
            link: Some(link), ..
        }) = &*self.stage()
        {
            link.close();
        }
        self.move_to(Stage::Nobody);
    }

    /// Goes to the device that shows `text` and asks it to pair.
    pub async fn join(&self, door: &Door, own: Id, name: &str, text: &str) -> Result<()> {
        let code = PairingCode::parse(text, now())?;
        let mut reached = Err(Error::Unreachable);
        for address in &code.addresses {
            reached = door.dial(*address, code.device).await;
            if reached.is_ok() {
                break;
            }
        }
        let link = Arc::new(reached?);
        let pairing = Pairing::start(own, &link)?;
        let hello = Message::new(MEET, json!({ "name": name }))
            .with_parts(vec![code.seen(&pairing, own).to_vec()]);
        let answer = link.call(&hello).await?;
        self.move_to(Stage::Compare(Met {
            pairing,
            name: clean(&answer.head["name"]),
            address: link.address(),
            link: Some(link),
            until: now() + CODE_LIFE_SECONDS,
            agreed: false,
        }));
        Ok(())
    }

    /// Another device came with the code that is shown here.
    pub fn met(&self, own: Id, name: &str, link: &Link, message: &Message) -> Result<Message> {
        let pairing = Pairing::start(own, link)?;
        let mut stage = self.stage();
        let Stage::Code { code, wrong } = &mut *stage else {
            return Err(Error::Denied);
        };
        if let Err(error) = code.check(&pairing, message.body(), now()) {
            *wrong += 1;
            if *wrong >= WRONG_CODES {
                *stage = Stage::Failed {
                    reason: "wrong_code",
                };
            }
            return Err(error);
        }
        *stage = Stage::Compare(Met {
            pairing,
            name: clean(&message.head["name"]),
            address: link.address(),
            link: None,
            until: now() + CODE_LIFE_SECONDS,
            agreed: false,
        });
        drop(stage);
        self.moved.send_modify(|count| *count += 1);
        Ok(Message::new(MEET, json!({ "name": name })))
    }

    /// The person at this device saw `digits` on both. On the device where the code was entered
    /// the rest is done by [`Meeting::finish`], which the caller has to run.
    pub fn agree(&self, digits: &str) -> Result<bool> {
        let mut stage = self.stage();
        let Stage::Compare(met) = &mut *stage else {
            return Err(Error::Denied);
        };
        if met.pairing.sas() != digits {
            *stage = Stage::Failed {
                reason: "different_digits",
            };
            return Err(Error::Denied);
        }
        met.agreed = true;
        let ours = met.link.is_some();
        drop(stage);
        self.moved.send_modify(|count| *count += 1);
        Ok(ours)
    }

    fn agreed(&self) -> Option<Met> {
        match &*self.stage() {
            Stage::Compare(met) if met.agreed => Some(met.clone()),
            _ => None,
        }
    }

    fn trust(&self, ledger: &Ledger, met: &Met, proof: &Signature) -> Result<()> {
        let digits = met.pairing.sas();
        let addresses: Vec<SocketAddr> = met.address.into_iter().collect();
        ledger.trust(&met.pairing, proof, &digits, &met.name, &addresses, now())?;
        self.move_to(Stage::Paired {
            name: met.name.clone(),
        });
        Ok(())
    }

    /// Tells the other device that this side agreed, and waits until its person did too.
    pub async fn finish(&self, ledger: &Ledger) -> Result<()> {
        let met = self.agreed().ok_or(Error::Denied)?;
        let link = met.link.clone().ok_or(Error::Denied)?;
        let proof = met.pairing.proof(ledger.key())?.to_bytes().to_vec();
        let agree = Message::new(AGREE, Value::Null).with_parts(vec![proof]);
        let limit = Duration::from_secs(CODE_LIFE_SECONDS);
        let done = async {
            let answer = link.call_within(&agree, limit).await?;
            self.trust(ledger, &met, &signature(&answer)?)
        }
        .await;
        link.close();
        if done.is_err() && self.agreed().is_some_and(|now| now.pairing == met.pairing) {
            self.move_to(Stage::Failed { reason: "refused" });
        }
        done
    }

    /// The other device agreed. It is trusted, and told so, once the person here agrees too.
    pub async fn confirmed(
        &self,
        ledger: &Ledger,
        link: &Link,
        message: &Message,
    ) -> Result<Message> {
        let pairing = Pairing::start(ledger.device(), link)?;
        let proof = signature(message)?;
        let mut moved = self.moved.subscribe();
        let wait = async {
            loop {
                moved.borrow_and_update();
                match &*self.stage() {
                    Stage::Compare(met) if met.pairing == pairing => {}
                    _ => return Err(Error::Denied),
                }
                if let Some(met) = self.agreed() {
                    return Ok(met);
                }
                moved.changed().await.map_err(|_| Error::Denied)?;
            }
        };
        let met = tokio::time::timeout(Duration::from_secs(CODE_LIFE_SECONDS), wait)
            .await
            .map_err(|_| Error::Denied)??;
        self.trust(ledger, &met, &proof)?;
        let ours = pairing.proof(ledger.key())?.to_bytes().to_vec();
        Ok(Message::new(AGREE, Value::Null).with_parts(vec![ours]))
    }
}

/// A QR code as one path of squares, each one unit wide.
pub(in crate::gateway) fn picture(text: &str) -> Value {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L) else {
        return Value::Null;
    };
    let width = code.width();
    let colors = code.to_colors();
    let dark = colors
        .iter()
        .enumerate()
        .filter(|(_, color)| **color == qrcode::Color::Dark);
    let path: String = dark
        .map(|(at, _)| format!("M{} {}h1v1h-1z", at % width, at / width))
        .collect();
    json!({"size": width, "path": path})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_meeting_opens_the_door_only_while_a_code_is_shown() {
        let meeting = Meeting::default();
        assert!(!meeting.is_open());
        assert_eq!(meeting.describe()["stage"], "none");
        let address = ["192.168.0.2:4000".parse().unwrap()];
        meeting.invite([1; 32], &address).unwrap();
        assert!(meeting.is_open());
        let shown = meeting.describe();
        assert_eq!(shown["stage"], "code");
        assert!(shown["qr"]["size"].as_u64().unwrap() > 20);
        assert!(shown["qr"]["path"].as_str().unwrap().starts_with("M0 0h1"));
        assert_eq!(meeting.agree("000000"), Err(Error::Denied));
        meeting.cancel();
        assert!(!meeting.is_open());
    }

    #[test]
    fn a_name_from_another_device_is_short_and_printable() {
        let name = clean(&json!(format!("a\n\u{7}{}", "b".repeat(200))));
        assert_eq!(name.len(), MOST_NAME);
        assert!(name.starts_with("ab"));
    }
}
