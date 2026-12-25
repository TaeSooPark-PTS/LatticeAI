//! Which topics of a broker the owner allowed.

use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_TOPIC: usize = 1_024;

/// Everything that is allowed with one broker. What is not here is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// Name that the owner gave the broker.
    pub broker: String,
    /// `host:port`.
    pub address: String,
    /// Name of the stored sign-in. Its content is never seen here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    /// Topics to read values from. `+` may stand for one level.
    #[serde(default)]
    pub read: Vec<String>,
    /// Topics that carry commands.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Topics to write to.
    #[serde(default)]
    pub write: Vec<String>,
}

fn refused(message: impl Into<String>) -> PackError {
    PackError::invalid(message)
}

/// Checks a topic. With `levels`, `+` may stand for any level but the first.
pub fn check_topic(topic: &str, levels: bool) -> PackResult<()> {
    if topic.is_empty() || topic.len() > MAX_TOPIC || topic.chars().any(char::is_control) {
        return Err(refused("is empty, too long or has control characters"));
    }
    if topic.contains('#') {
        return Err(refused(
            "`#` would allow everything below a topic; name the topics",
        ));
    }
    if topic.starts_with('$') {
        return Err(refused("topics that begin with `$` belong to the broker"));
    }
    for (place, level) in topic.split('/').enumerate() {
        if level.contains('+') && (!levels || level != "+" || place == 0) {
            return Err(refused(
                "`+` may only stand for a whole level after the first, in topics to read",
            ));
        }
    }
    Ok(())
}

/// Whether a topic of a message is covered by an allowed topic.
pub fn covers(filter: &str, topic: &str) -> bool {
    let mut allowed = filter.split('/');
    let mut given = topic.split('/');
    loop {
        match (allowed.next(), given.next()) {
            (None, None) => return true,
            (Some("+"), Some(_)) => {}
            (Some(left), Some(right)) if left == right => {}
            _ => return false,
        }
    }
}

impl Policy {
    pub fn check(&self) -> PackResult<()> {
        let (host, port) = self
            .address
            .rsplit_once(':')
            .ok_or_else(|| refused("needs `host:port`").at("/address"))?;
        let plain = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
        if !plain || port.parse::<u16>().map_or(true, |port| port == 0) {
            return Err(refused("needs `host:port`").at("/address"));
        }
        for (name, topics, levels) in [
            ("read", &self.read, true),
            ("commands", &self.commands, false),
            ("write", &self.write, false),
        ] {
            for (place, topic) in topics.iter().enumerate() {
                check_topic(topic, levels).map_err(|error| error.at(format!("/{name}/{place}")))?;
            }
        }
        for (place, topic) in self.commands.iter().enumerate() {
            let here = format!("/commands/{place}");
            if self.read.iter().any(|filter| covers(filter, topic)) {
                return Err(refused("is also a topic to read").at(here));
            }
            if self.write.contains(topic) {
                return Err(
                    refused("is also a topic to write, which would answer itself").at(here),
                );
            }
        }
        if self.read.is_empty() && self.commands.is_empty() && self.write.is_empty() {
            return Err(refused("allows no topic").at("/read"));
        }
        Ok(())
    }
}

fn key(broker: &str) -> String {
    format!("broker/{}", digest(&[broker]))
}

/// A short fixed name for texts of any length. The lengths keep the parts apart.
pub fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn damaged(_: serde_json::Error) -> PackError {
    PackError::internal("the allowed topics are damaged")
}

pub fn save(host: &dyn Host, policy: &Policy) -> PackResult<()> {
    host.store_apply(&[StoreOp::Put {
        key: key(&policy.broker),
        value: Bytes(serde_json::to_vec(policy).map_err(damaged)?),
        expected: None,
    }])
    .map(|_| ())
}

pub fn load(host: &dyn Host, broker: &str) -> PackResult<Policy> {
    let entry = host.store_get(&key(broker))?.ok_or_else(|| {
        PackError::new(
            ErrorCode::NotFound,
            "nothing is allowed with this broker yet",
        )
        .at("/broker")
    })?;
    let policy: Policy = serde_json::from_slice(&entry.value.0).map_err(damaged)?;
    policy.check()?;
    Ok(policy)
}

pub fn all(host: &dyn Host) -> PackResult<Vec<Policy>> {
    let mut policies = host
        .store_scan("broker/", None, 200)?
        .iter()
        .map(|entry| serde_json::from_slice(&entry.value.0).map_err(damaged))
        .collect::<PackResult<Vec<Policy>>>()?;
    policies.sort_by(|a, b| a.broker.cmp(&b.broker));
    Ok(policies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_topics_are_refused() {
        for topic in [
            "#",
            "집/#",
            "집/거실#",
            "+",
            "+/온도",
            "집/+온도",
            "$SYS/broker",
            "$share/a/집",
            "",
            "a\0",
        ] {
            assert!(check_topic(topic, true).is_err(), "{topic}");
        }
        for topic in ["집/+/온도", "공장/1호기/진동", "a", "/a"] {
            assert!(check_topic(topic, true).is_ok(), "{topic}");
        }
        assert!(check_topic("집/+/온도", false).is_err());
    }

    #[test]
    fn a_level_covers_one_level() {
        assert!(covers("집/+/온도", "집/거실/온도"));
        assert!(!covers("집/+/온도", "집/거실/안/온도"));
        assert!(!covers("집/+", "집"));
        assert!(!covers("집", "집/거실"));
        assert!(!covers("집/거실", "집/거실 "));
    }
}
