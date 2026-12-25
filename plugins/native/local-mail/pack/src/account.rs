//! Which servers and folders belong to an account.

use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const PREFIX: &str = "account/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    /// Address that mails are sent from.
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    pub imap: String,
    pub smtp: String,
    pub credential: String,
    /// Folder that deleted mails move to. Without it they are deleted for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash: Option<String>,
}

/// A digest that no other list of texts shares.
pub fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let digest = hash.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Accepts plain mail addresses, which cannot carry a second one or a command.
pub fn check_address(address: &str, field: &str) -> PackResult<()> {
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~.-".contains(&byte))
    };
    let parts = address.rsplit_once('@');
    if address.len() <= 254 && parts.is_some_and(|(name, host)| plain(name) && plain(host)) {
        Ok(())
    } else {
        Err(PackError::invalid("this is not a plain mail address").at(field))
    }
}

pub fn check_server(server: &str, field: &str) -> PackResult<()> {
    let good = server.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-[]:".contains(&byte))
            && port.parse::<u16>().is_ok_and(|port| port > 0)
    });
    if good {
        Ok(())
    } else {
        Err(PackError::invalid("write the server as host:port").at(field))
    }
}

/// Refuses line ends and other control characters.
pub fn check_line(text: &str, field: &str) -> PackResult<()> {
    if text.chars().any(char::is_control) {
        Err(PackError::invalid("this must be one line").at(field))
    } else {
        Ok(())
    }
}

impl Account {
    pub fn check(&self) -> PackResult<()> {
        check_line(&self.name, "/name")?;
        check_line(self.sender.as_deref().unwrap_or(""), "/sender")?;
        check_line(self.trash.as_deref().unwrap_or(""), "/trash")?;
        check_address(&self.address, "/address")?;
        check_server(&self.imap, "/imap")?;
        check_server(&self.smtp, "/smtp")
    }

    pub fn save(&self, host: &dyn Host) -> PackResult<()> {
        host.store_apply(&[StoreOp::Put {
            key: format!("{PREFIX}{}", digest(&[&self.name])),
            value: to_bytes(self)?,
            expected: None,
        }])?;
        Ok(())
    }

    pub fn load(host: &dyn Host, name: &str) -> PackResult<Self> {
        let entry = host.store_get(&format!("{PREFIX}{}", digest(&[name])))?;
        let entry = entry.ok_or_else(|| {
            PackError::new(ErrorCode::NotFound, "there is no account of this name").at("/account")
        })?;
        from_bytes(&entry.value)
    }

    pub fn all(host: &dyn Host) -> PackResult<Vec<Self>> {
        let entries = host.store_scan(PREFIX, None, 100)?;
        entries
            .iter()
            .map(|entry| from_bytes(&entry.value))
            .collect()
    }
}

pub fn to_bytes<T: Serialize>(value: &T) -> PackResult<Bytes> {
    serde_json::to_vec(value)
        .map(Bytes)
        .map_err(|error| PackError::internal(error.to_string()))
}

pub fn from_bytes<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> PackResult<T> {
    serde_json::from_slice(&bytes.0)
        .map_err(|_| PackError::internal("the stored mail data is damaged"))
}
