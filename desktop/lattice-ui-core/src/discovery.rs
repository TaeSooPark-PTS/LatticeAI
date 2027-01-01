//! Finds the host that runs on this machine and the token of this installation.

use std::fmt;
use std::path::{Path, PathBuf};

use lattice_egress::policy::Reach;
use lattice_egress::Url;
use serde::Deserialize;

pub const DISCOVERY_ENV: &str = "LATTICEAI_HOST_DISCOVERY";
pub const DISCOVERY_SCHEMA: &str = "lattice.host.v1";
const DATA_DIR: &str = ".ltcai";
const DISCOVERY_FILE: &str = "host.json";

/// The token of this installation. Its value never reaches a log.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalToken(String);

impl LocalToken {
    /// Takes only what the host itself would issue, so that it fits into a header and an address.
    pub fn new(value: &str) -> Option<Self> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        (!value.is_empty() && value.bytes().all(plain)).then(|| Self(value.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LocalToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LocalToken([redacted])")
    }
}

/// A host on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub origin: Url,
    pub token: Option<LocalToken>,
}

#[derive(Deserialize)]
struct Record {
    schema: String,
    origin: String,
    #[serde(default)]
    token: Option<String>,
}

impl Host {
    /// Accepts an address of this machine only, without a path or a sign-in.
    pub fn new(origin: &str, token: Option<&str>) -> Option<Self> {
        let origin = Url::parse(origin).ok()?;
        let plain = matches!(origin.scheme(), "http" | "https")
            && origin.username().is_empty()
            && origin.password().is_none()
            && origin.path() == "/"
            && origin.query().is_none()
            && origin.fragment().is_none();
        let token = match token {
            Some(token) => Some(LocalToken::new(token)?),
            None => None,
        };
        (plain && Reach::of_url(&origin) == Reach::Loopback).then_some(Self { origin, token })
    }

    pub fn read(path: &Path) -> Option<Self> {
        let record: Record = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        if record.schema != DISCOVERY_SCHEMA {
            return None;
        }
        Self::new(&record.origin, record.token.as_deref())
    }

    pub fn find() -> Option<Self> {
        Self::read(&discovery_path()?)
    }
}

fn discovery_path() -> Option<PathBuf> {
    match std::env::var_os(DISCOVERY_ENV).filter(|value| !value.is_empty()) {
        Some(explicit) => Some(PathBuf::from(explicit)),
        None => data_dir().map(|dir| dir.join(DISCOVERY_FILE)),
    }
}

/// The private directory of this application.
pub fn data_dir() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(DATA_DIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_address_of_this_machine_is_a_host() {
        for origin in [
            "http://127.0.0.1:4825",
            "http://localhost:4825/",
            "http://[::1]:4825",
        ] {
            assert!(Host::new(origin, None).is_some(), "{origin}");
        }
        for origin in [
            "http://192.168.0.2:4825",
            "http://127.0.0.1.example.com",
            "https://example.com",
            "http://user@127.0.0.1:4825",
            "http://127.0.0.1:4825/app",
            "file:///etc/hosts",
            "",
        ] {
            assert!(Host::new(origin, None).is_none(), "{origin}");
        }
    }

    #[test]
    fn a_token_is_never_printed_and_must_fit_a_header() {
        let host = Host::new("http://127.0.0.1:4825", Some("sec-ret_9")).unwrap();
        assert!(!format!("{host:?}").contains("sec-ret_9"));
        for token in ["", "a b", "a\r\nb", "a&b=c"] {
            assert!(
                Host::new("http://127.0.0.1:4825", Some(token)).is_none(),
                "{token:?}"
            );
        }
    }

    #[test]
    fn a_record_of_another_kind_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.json");
        let record = |schema: &str| {
            format!(r#"{{"schema":"{schema}","origin":"http://127.0.0.1:4830","token":"abc"}}"#)
        };
        assert!(Host::read(&path).is_none());
        std::fs::write(&path, record("lattice.host.v9")).unwrap();
        assert!(Host::read(&path).is_none());
        std::fs::write(&path, record(DISCOVERY_SCHEMA)).unwrap();
        assert_eq!(Host::read(&path).unwrap().origin.port(), Some(4830));
    }
}
