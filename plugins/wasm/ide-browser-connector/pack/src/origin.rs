//! Where a page really comes from, and signs that somebody pretends otherwise.

use std::collections::BTreeSet;

use serde::Serialize;
use sha2::{Digest, Sha256};
use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Origin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl Origin {
    pub fn of(url: &Url) -> Option<Self> {
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        Some(Self {
            scheme: url.scheme().into(),
            host: url.host_str()?.trim_end_matches('.').to_ascii_lowercase(),
            port: url.port_or_known_default()?,
        })
    }

    pub fn parse(text: &str) -> Option<Self> {
        Url::parse(text).ok().as_ref().and_then(Self::of)
    }

    /// Whether what is typed can be read on the way.
    pub fn is_private(&self) -> bool {
        self.scheme == "https"
            || self.host == "localhost"
            || self.host.ends_with(".localhost")
            || matches!(Host::parse(&self.host), Ok(Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(Host::parse(&self.host), Ok(Host::Ipv6(ip)) if ip.is_loopback())
    }

    /// The host as a person reads it.
    pub fn shown(&self) -> String {
        idna::domain_to_unicode(&self.host).0
    }
}

/// Joins texts so that no two lists share a digest.
pub fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let digest = hash.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Script {
    Latin,
    Greek,
    Cyrillic,
    EastAsian,
    Other,
}

fn script(letter: char) -> Option<Script> {
    if !letter.is_alphabetic() {
        return None;
    }
    Some(match u32::from(letter) {
        0x41..=0x24f | 0x1e00..=0x1eff => Script::Latin,
        0x370..=0x3ff | 0x1f00..=0x1fff => Script::Greek,
        0x400..=0x52f => Script::Cyrillic,
        0x1100..=0x11ff | 0x3040..=0x318f | 0x3400..=0x9fff | 0xac00..=0xd7af => Script::EastAsian,
        _ => Script::Other,
    })
}

/// Cyrillic and Greek letters that look like Latin ones.
const LOOKALIKES: &str = "аеорсухіјѕһԁԛԝӏɡοανερτυικ";

/// Whether a host is written to look like another one.
pub fn looks_like_another(host: &str) -> bool {
    host.split('.').any(|label| {
        let scripts: BTreeSet<Script> = label.chars().filter_map(script).collect();
        let disguised = scripts.contains(&Script::Cyrillic) || scripts.contains(&Script::Greek);
        let mut letters = label.chars().filter(|letter| letter.is_alphabetic());
        disguised && (scripts.len() > 1 || letters.all(|letter| LOOKALIKES.contains(letter)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_have_one_form() {
        let origin = Origin::parse("HTTPS://Bank.Example.:443/login?a=1#b");
        let expected = Origin {
            scheme: "https".into(),
            host: "bank.example".into(),
            port: 443,
        };
        assert_eq!(origin, Some(expected));
        assert_eq!(
            Origin::parse("https://bank.example@evil.example/")
                .map(|o| o.host)
                .as_deref(),
            Some("evil.example")
        );
        for text in [
            "null",
            "",
            "javascript:alert(1)",
            "data:text/html,a",
            "file:///etc/hosts",
        ] {
            assert_eq!(Origin::parse(text), None, "{text}");
        }
    }

    #[test]
    fn disguised_hosts_are_noticed() {
        let shown = |url: &str| Origin::parse(url).map(|origin| origin.shown());
        assert_eq!(shown("https://한국은행.kr").as_deref(), Some("한국은행.kr"));
        for host in ["аpple.com", "раураӏ.com", "gοοgle.com"] {
            assert!(looks_like_another(host), "{host}");
        }
        for host in [
            "apple.com",
            "한국은행.kr",
            "kb국민은행.kr",
            "пример.рф",
            "müller.de",
        ] {
            assert!(!looks_like_another(host), "{host}");
        }
    }
}
