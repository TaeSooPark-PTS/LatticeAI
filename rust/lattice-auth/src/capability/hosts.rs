use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::Refusal;

const WILDCARD: &str = "*.";
const ANY: &str = "*";

/// One port of one host, or of every name below a domain written as `*.example.com`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawRule")]
pub struct HostRule {
    host: String,
    port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    host: String,
    port: u16,
}

impl TryFrom<RawRule> for HostRule {
    type Error = Refusal;

    fn try_from(raw: RawRule) -> Result<Self, Refusal> {
        let rule = if raw.host == ANY {
            Self::any(raw.port)?
        } else {
            Self::new(&raw.host, raw.port)?
        };
        if rule.host == raw.host {
            Ok(rule)
        } else {
            Err(Refusal::Scope)
        }
    }
}

impl HostRule {
    /// The domain of a wildcard needs at least two parts, so `*.com` is refused. The names below
    /// a wildcard do not include the domain itself.
    pub fn new(host: &str, port: u16) -> Result<Self, Refusal> {
        if port == 0 {
            return Err(Refusal::Scope);
        }
        let host = match host.strip_prefix(WILDCARD) {
            Some(domain) => {
                let domain = plain_host(domain).ok_or(Refusal::Scope)?;
                if domain.parse::<IpAddr>().is_ok() || !domain.contains('.') {
                    return Err(Refusal::Scope);
                }
                format!("{WILDCARD}{domain}")
            }
            None => plain_host(host).ok_or(Refusal::Scope)?,
        };
        Ok(Self { host, port })
    }

    /// One port of every host, for a person who browses. [`HostRule::new`] never makes this, so a
    /// manifest or a model cannot ask for it by name.
    pub fn any(port: u16) -> Result<Self, Refusal> {
        if port == 0 {
            return Err(Refusal::Scope);
        }
        Ok(Self {
            host: ANY.to_owned(),
            port,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub(super) fn covers(&self, other: &Self) -> bool {
        self.port == other.port
            && (self.host == ANY
                || self.host == other.host
                || self.host.strip_prefix(WILDCARD).is_some_and(|domain| {
                    let name = other.host.strip_prefix(WILDCARD).unwrap_or(&other.host);
                    name.strip_suffix(domain)
                        .is_some_and(|below| below.len() > 1 && below.ends_with('.'))
                }))
    }

    pub(super) fn allows(&self, host: &str, port: u16) -> bool {
        plain_host(host).is_some_and(|host| self.covers(&Self { host, port }))
    }
}

/// One spelling per host. A name that some resolvers read as a number is no host.
fn plain_host(raw: &str) -> Option<String> {
    let bare = raw
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(raw);
    if let Ok(address) = bare.parse::<IpAddr>() {
        return Some(address.to_canonical().to_string());
    }
    let name = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    if name.is_empty() || name.len() > 253 || !name.split('.').all(is_label) {
        return None;
    }
    let last = name.rsplit('.').next()?;
    let numeric = last.bytes().all(|byte| byte.is_ascii_digit()) || last.starts_with("0x");
    (!numeric).then_some(name)
}

fn is_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}
