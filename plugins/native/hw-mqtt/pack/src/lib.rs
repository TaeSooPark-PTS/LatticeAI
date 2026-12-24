//! Reads values and commands from an MQTT broker and publishes to it, only on topics that the
//! owner allowed.

pub mod collect;
pub mod ledger;
pub mod link;
pub mod packet;
pub mod policy;

use std::time::Duration;

use lattice_pack_sdk::{input, EffectRequest, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::collect::{collect, Limits};
use crate::link::Link;
use crate::policy::{all, digest, load, save, Policy};

const ALLOW: &str = "mqtt.allow";
const PUBLISH: &str = "mqtt.publish";

/// The pack.
#[derive(Debug, Default)]
pub struct HwMqtt;

#[derive(Deserialize)]
struct CollectInput {
    broker: String,
    #[serde(default = "usual_time")]
    seconds: u64,
    #[serde(default = "usual_messages")]
    max_messages: u64,
}

fn usual_time() -> u64 {
    10
}

fn usual_messages() -> u64 {
    10_000
}

#[derive(Deserialize)]
struct PublishInput {
    broker: String,
    messages: Vec<Outgoing>,
}

#[derive(Deserialize, Serialize)]
struct Outgoing {
    topic: String,
    text: String,
}

fn ask(host: &dyn Host, kind: &str, summary: String, payload: Value) -> PackResult<()> {
    let grant = host.authorize(&EffectRequest {
        kind: kind.into(),
        summary,
        payload,
    })?;
    if grant.id.is_empty() {
        return Err(PackError::denied("this was not approved"));
    }
    Ok(())
}

/// A name for one session, which no other session has.
fn client(request: &Request) -> String {
    let name = digest(&[&request.seed.to_string(), &request.now_ms.to_string()]);
    format!("lattice{}", &name[..16])
}

fn allow(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let policy: Policy = input(request)?;
    policy.check()?;
    let summary = if request.locale.starts_with("ko") {
        format!(
            "{} ({}): 읽기 토픽 {}개, 명령 토픽 {}개, 쓰기 토픽 {}개를 허용합니다.",
            policy.broker,
            policy.address,
            policy.read.len(),
            policy.commands.len(),
            policy.write.len()
        )
    } else {
        format!(
            "Allow {} topics to read, {} with commands and {} to write with {} ({}).",
            policy.read.len(),
            policy.commands.len(),
            policy.write.len(),
            policy.broker,
            policy.address
        )
    };
    ask(host, ALLOW, summary, json!(policy))?;
    save(host, &policy)?;
    Outcome::of(&policy)
}

fn publish(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: PublishInput = input(request)?;
    let policy = load(host, &input.broker)?;
    for (place, message) in input.messages.iter().enumerate() {
        if !policy.write.contains(&message.topic) {
            return Err(PackError::denied("writing to this topic is not allowed")
                .at(format!("/messages/{place}/topic")));
        }
    }
    let count = input.messages.len();
    let summary = if request.locale.starts_with("ko") {
        format!(
            "{} ({})에 메시지 {count}개를 보냅니다.",
            policy.broker, policy.address
        )
    } else {
        format!(
            "Send {count} messages to {} ({}).",
            policy.broker, policy.address
        )
    };
    let payload = json!({"address": policy.address, "messages": input.messages});
    ask(host, PUBLISH, summary, payload)?;
    let mut link = Link::open(host, &policy, &client(request))?;
    for (place, message) in input.messages.iter().enumerate() {
        link.publish(place as u16 + 1, &message.topic, message.text.as_bytes())
            .map_err(|error| {
                let message = format!("{place} of {count} messages arrived; {}", error.message);
                PackError::new(error.code, message).at(format!("/messages/{place}"))
            })?;
    }
    Ok(Outcome::json(json!({"arrived": count})))
}

impl Pack for HwMqtt {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "allow" => allow(host, request),
            "allowed" => Ok(Outcome::json(json!({"brokers": all(host)?}))),
            "collect" => {
                let input: CollectInput = input(request)?;
                let policy = load(host, &input.broker)?;
                let limits = Limits {
                    time: Duration::from_secs(input.seconds),
                    messages: input.max_messages,
                };
                collect(host, &policy, &client(request), request.now_ms, limits)
            }
            "publish" => publish(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
