//! Secrets that are put into a request at the last step before it leaves.
//!
//! A caller names a credential and never holds its value. The vault gives a
//! value only to a request for the origin that the credential belongs to, and
//! has no way to read a value back.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;

use lattice_base::redact::REDACTION;
use lattice_base::runtime::lock;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::fault::{Fault, FaultKind};
use crate::http_client::HttpPurpose;
use crate::policy::{self, Hosts, Reach, Rule};
use crate::stream::SignIn;

/// Shorter values are too common to be told from ordinary words.
pub(crate) const SHORTEST_SECRET: usize = 8;

/// A header value, or a name and a password, that belongs to one origin.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    name: String,
    origin: String,
    form: Form,
    secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Form {
    Header { header: String, prefix: String },
    SignIn { user: String },
}

/// Why a credential cannot be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialError {
    /// The address has no host, or its host needs https.
    Origin,
    /// The header name or value holds characters that HTTP does not allow.
    Header,
    Empty,
    /// The secret has fewer than eight characters, so it cannot be told from
    /// ordinary text when requests are searched for it.
    Short,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Origin => "a credential needs an https origin",
            Self::Header => "the credential does not fit in a header",
            Self::Empty => "the credential is empty",
            Self::Short => "the credential is shorter than eight characters",
        })
    }
}

impl std::error::Error for CredentialError {}

impl Credential {
    /// A secret that `url`'s origin expects as `Authorization: Bearer`.
    pub fn bearer(name: &str, url: &str, secret: &str) -> Result<Self, CredentialError> {
        Self::header(name, url, AUTHORIZATION.as_str(), "Bearer ", secret)
    }

    /// A secret that `url`'s origin expects in `header`, after `prefix`.
    pub fn header(
        name: &str,
        url: &str,
        header: &str,
        prefix: &str,
        secret: &str,
    ) -> Result<Self, CredentialError> {
        let form = Form::Header {
            header: header.to_ascii_lowercase(),
            prefix: prefix.to_owned(),
        };
        let credential = Self::of(name, url, form, secret)?;
        credential.entry().ok_or(CredentialError::Header)?;
        Ok(credential)
    }

    /// A name and a password for a stream that is not HTTP.
    pub fn sign_in(
        name: &str,
        url: &str,
        user: &str,
        password: &str,
    ) -> Result<Self, CredentialError> {
        if user.trim().is_empty() {
            return Err(CredentialError::Empty);
        }
        if [user, password]
            .iter()
            .any(|text| text.contains(char::is_control))
        {
            return Err(CredentialError::Header);
        }
        let form = Form::SignIn {
            user: user.to_owned(),
        };
        Self::of(name, url, form, password)
    }

    fn of(name: &str, url: &str, form: Form, secret: &str) -> Result<Self, CredentialError> {
        let url = Url::parse(url).map_err(|_| CredentialError::Origin)?;
        let guarded = url.scheme() == "https" || Reach::of_url(&url) != Reach::Internet;
        if url.host_str().is_none() || !guarded {
            return Err(CredentialError::Origin);
        }
        if secret.trim().is_empty() {
            return Err(CredentialError::Empty);
        }
        if secret.len() < SHORTEST_SECRET {
            return Err(CredentialError::Short);
        }
        Ok(Self {
            name: name.to_owned(),
            origin: policy::origin(&url),
            form,
            secret: secret.to_owned(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn entry(&self) -> Option<(HeaderName, HeaderValue)> {
        let Form::Header { header, prefix } = &self.form else {
            return None;
        };
        let name = header.parse().ok()?;
        let mut value = HeaderValue::from_str(&format!("{prefix}{}", self.secret)).ok()?;
        value.set_sensitive(true);
        Some((name, value))
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credential")
            .field("name", &self.name)
            .field("origin", &self.origin)
            .field("form", &self.form)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
struct Kept {
    credential: Credential,
    version: u64,
}

/// The credentials of the user, by name.
#[derive(Debug, Default)]
pub struct Vault {
    kept: Mutex<(u64, BTreeMap<String, Kept>)>,
}

impl Vault {
    /// Keeps a credential in place of an earlier one of the same name.
    pub fn put(&self, credential: Credential) {
        let mut kept = lock(&self.kept);
        kept.0 += 1;
        let version = kept.0;
        kept.1.insert(
            credential.name.clone(),
            Kept {
                credential,
                version,
            },
        );
    }

    /// Keeps a credential whose name stands for its value, and returns the name.
    pub(crate) fn keep(&self, credential: Credential) -> String {
        let name = credential.name.clone();
        let known = lock(&self.kept)
            .1
            .get(&name)
            .is_some_and(|kept| kept.credential == credential);
        if !known {
            self.put(credential);
        }
        name
    }

    /// Forgets a credential and reports whether there was one.
    pub fn remove(&self, name: &str) -> bool {
        lock(&self.kept).1.remove(name).is_some()
    }

    /// Adds the named credential to a request, or refuses the request.
    pub(crate) fn inject(
        &self,
        name: &str,
        purpose: HttpPurpose,
        url: &Url,
        headers: &mut HeaderMap,
    ) -> Result<(), Fault> {
        let kept = lock(&self.kept);
        let missing = || {
            Fault::new(
                FaultKind::Credential,
                "there is no such credential for this address",
            )
        };
        let credential = kept
            .1
            .get(name)
            .map(|entry| &entry.credential)
            .filter(|credential| credential.origin == policy::origin(url))
            .ok_or_else(missing)?;
        let (header, value) = credential.entry().ok_or_else(missing)?;
        // WHY: a redirect to another host drops Authorization but keeps other headers.
        if Rule::of(purpose).hosts == Hosts::Any && header != AUTHORIZATION {
            return Err(missing());
        }
        headers.insert(header, value);
        Ok(())
    }

    /// The named sign-in for a stream to this address.
    pub(crate) fn sign_in(&self, name: &str, url: &Url) -> Result<SignIn, Fault> {
        lock(&self.kept)
            .1
            .get(name)
            .map(|entry| &entry.credential)
            .filter(|credential| credential.origin == policy::origin(url))
            .and_then(|credential| match &credential.form {
                Form::SignIn { user } => Some(SignIn {
                    user: user.clone(),
                    password: credential.secret.clone(),
                }),
                Form::Header { .. } => None,
            })
            .ok_or_else(|| {
                Fault::new(
                    FaultKind::Credential,
                    "there is no such sign-in for this address",
                )
            })
    }

    /// Whether the text holds the secret of any credential.
    pub(crate) fn known_in(&self, text: &str) -> bool {
        lock(&self.kept)
            .1
            .values()
            .any(|kept| text.contains(&kept.credential.secret))
    }

    /// Whether every secret in the text belongs to this origin.
    pub(crate) fn may_receive(&self, text: &str, origin: &str) -> bool {
        let kept = lock(&self.kept);
        let mut found = kept
            .1
            .values()
            .map(|kept| &kept.credential)
            .filter(|credential| text.contains(&credential.secret))
            .peekable();
        found.peek().is_none() || found.any(|credential| credential.origin == origin)
    }

    /// The text with a mark in place of every secret of a credential.
    pub(crate) fn redacted(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for kept in lock(&self.kept).1.values() {
            text = text.replace(&kept.credential.secret, REDACTION);
        }
        text
    }

    /// The named credential with a number that grows with every change.
    pub(crate) fn versioned(&self, name: &str) -> Option<(u64, Credential)> {
        lock(&self.kept)
            .1
            .get(name)
            .map(|kept| (kept.version, kept.credential.clone()))
    }
}

#[cfg(test)]
mod tests;
