use std::fmt;

/// Why a key could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// The data folder is protected and nothing has opened it in this process.
    Locked(String),
    /// The key or code given does not open this data folder.
    WrongKey,
    /// The key that sealed this content was destroyed on purpose.
    Destroyed(String),
    /// The content does not match its seal, or the key file cannot be read.
    Damaged(String),
    /// The device keystore refused or failed.
    Keystore(String),
    /// This device or build has no such keystore.
    Unsupported(String),
    /// The request does not fit the state of the key file.
    Invalid(String),
    Io(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked(detail) => write!(f, "the data folder is locked: {detail}"),
            Self::WrongKey => f.write_str("this key does not open the data folder"),
            Self::Destroyed(scope) => write!(f, "the key for {scope} was destroyed"),
            Self::Damaged(detail) => write!(f, "sealed data is damaged: {detail}"),
            Self::Keystore(detail) => write!(f, "the device keystore failed: {detail}"),
            Self::Unsupported(detail) => write!(f, "not available on this device: {detail}"),
            Self::Invalid(detail) => f.write_str(detail),
            Self::Io(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for VaultError {}

impl From<VaultError> for std::io::Error {
    fn from(error: VaultError) -> Self {
        let kind = match error {
            VaultError::Locked(_) | VaultError::WrongKey => std::io::ErrorKind::PermissionDenied,
            VaultError::Damaged(_) => std::io::ErrorKind::InvalidData,
            _ => std::io::ErrorKind::Other,
        };
        Self::new(kind, error)
    }
}

pub(crate) fn io(what: &str, path: &std::path::Path, error: &std::io::Error) -> VaultError {
    VaultError::Io(format!("cannot {what} {}: {error}", path.display()))
}
