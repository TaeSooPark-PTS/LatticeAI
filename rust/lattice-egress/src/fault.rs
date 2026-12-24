//! Failures on the way out that are not a [`reqwest::Error`].

use std::error::Error as StdError;
use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};

use crate::permit::PermitRefusal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultKind {
    Timeout,
    Connect,
    Request,
    Body,
    Decode,
    Redirect,
    /// The permit did not cover the request.
    Permit(PermitRefusal),
    /// The permission was taken back while the request ran.
    Revoked,
    /// No credential of that name exists for that origin.
    Credential,
    /// `lattice-egressd` is missing, changed, waiting to restart, or ended.
    Program,
    /// The other side of the pipe broke the protocol.
    Protocol,
}

/// What went wrong, without the address of the request, which may hold a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    kind: FaultKind,
    detail: String,
}

impl Fault {
    pub(crate) fn new(kind: FaultKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub(crate) fn revoked() -> Self {
        Self::new(FaultKind::Revoked, "the permission to send was withdrawn")
    }

    pub fn kind(&self) -> FaultKind {
        self.kind
    }
}

impl From<PermitRefusal> for Fault {
    fn from(refusal: PermitRefusal) -> Self {
        Self::new(FaultKind::Permit(refusal), refusal.to_string())
    }
}

impl From<reqwest::Error> for Fault {
    fn from(error: reqwest::Error) -> Self {
        let kind = if error.is_timeout() {
            FaultKind::Timeout
        } else if error.is_connect() {
            FaultKind::Connect
        } else if error.is_redirect() {
            FaultKind::Redirect
        } else if error.is_decode() {
            FaultKind::Decode
        } else if error.is_body() {
            FaultKind::Body
        } else {
            FaultKind::Request
        };
        let error = error.without_url();
        let mut detail = error.to_string();
        let mut cause = StdError::source(&error);
        while let Some(inner) = cause {
            detail.push_str(": ");
            detail.push_str(&inner.to_string());
            cause = inner.source();
        }
        Self::new(kind, detail)
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl StdError for Fault {}

impl From<Fault> for io::Error {
    fn from(fault: Fault) -> Self {
        let kind = match fault.kind {
            FaultKind::Timeout => io::ErrorKind::TimedOut,
            FaultKind::Revoked | FaultKind::Permit(_) => io::ErrorKind::PermissionDenied,
            _ => io::ErrorKind::ConnectionAborted,
        };
        Self::new(kind, fault)
    }
}
