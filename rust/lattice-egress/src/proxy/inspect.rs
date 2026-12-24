//! Looks for secrets in everything that a request is about to send.
//!
//! Content for a model provider is sent without the secrets that were found.
//! Any other request that holds a secret outside its credential is refused.
//! Archives and encrypted content are not opened.

use lattice_base::redact::{detect_sensitive_findings, redact_secret_text, REDACTION};
use reqwest::header::{HeaderMap, HeaderName, AUTHORIZATION, CONTENT_ENCODING, COOKIE};
use reqwest::{Request, Url};
use serde_json::Value;

use crate::credentials::{Vault, SHORTEST_SECRET};
use crate::http_client::HttpPurpose;
use crate::policy::{self, Hosts, Reach, Refusal, Rule};

/// Where the address of a request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Caller,
    /// The server named the address in a redirect, so its keys are its own.
    Server,
}

/// Takes secrets out of a request and counts them, or refuses the request.
pub(super) fn inspect(
    request: &mut Request,
    purpose: HttpPurpose,
    source: Source,
    vault: &Vault,
) -> Result<usize, Refusal> {
    let scan = Scan { purpose, vault };
    let origin = policy::origin(request.url());
    scan.address(request.url(), &origin, source)?;
    scan.headers(request.headers(), &origin)?;
    let Some(body) = request
        .body()
        .filter(|_| !is_own(purpose, Reach::of_url(request.url())))
    else {
        return Ok(0);
    };
    let encoded = request
        .headers()
        .get(CONTENT_ENCODING)
        .is_some_and(|coding| coding.as_bytes() != b"identity");
    let content = body.as_bytes().filter(|_| !encoded);
    let content = content.ok_or(Refusal::Unscannable)?;
    match scan.content(content)? {
        None => Ok(0),
        Some((cleaned, count)) => {
            // WHY: a length that the caller set belongs to the content before the change.
            request
                .headers_mut()
                .remove(reqwest::header::CONTENT_LENGTH);
            *request.body_mut() = Some(cleaned.into());
            Ok(count)
        }
    }
}

/// Whether the content goes to the user's own service on the local network.
pub(super) fn is_own(purpose: HttpPurpose, reach: Reach) -> bool {
    let local = matches!(
        purpose,
        HttpPurpose::LocalWorker | HttpPurpose::LocalService | HttpPurpose::LocalBridge
    );
    local && reach != Reach::Internet
}

/// Takes secrets out of one message of an open socket.
pub(super) fn inspect_message(
    content: &[u8],
    purpose: HttpPurpose,
    vault: &Vault,
) -> Result<Option<(Vec<u8>, usize)>, Refusal> {
    Scan { purpose, vault }.content(content)
}

struct Scan<'a> {
    purpose: HttpPurpose,
    vault: &'a Vault,
}

impl Scan<'_> {
    /// Whether the operator chose the host, so that credentials may go there.
    fn configured(&self) -> bool {
        Rule::of(self.purpose).hosts != Hosts::Any
    }

    fn holds_secret(&self, text: &str) -> bool {
        self.vault.known_in(text) || looks_secret(text)
    }

    fn address(&self, url: &Url, origin: &str, source: Source) -> Result<(), Refusal> {
        let keyed = !url.username().is_empty() || url.password().is_some();
        if keyed && !self.configured() {
            return Err(Refusal::Secret);
        }
        let suspicious = |text: &str| match source {
            Source::Caller => self.holds_secret(text),
            Source::Server => self.vault.known_in(text),
        };
        let path = decoded(url.path());
        if suspicious(&path) || suspicious(&decoded(&path)) {
            return Err(Refusal::Secret);
        }
        for (name, value) in url.query_pairs() {
            if names_secret(&name) || name == "key" {
                let refused = if self.configured() {
                    !self.vault.may_receive(&value, origin)
                } else {
                    source == Source::Caller && is_secret_value(&value)
                };
                if refused || (source == Source::Server && self.vault.known_in(&value)) {
                    return Err(Refusal::Secret);
                }
            } else if suspicious(&name) || suspicious(&value) || suspicious(&decoded(&value)) {
                return Err(Refusal::Secret);
            }
        }
        Ok(())
    }

    fn headers(&self, headers: &HeaderMap, origin: &str) -> Result<(), Refusal> {
        for (name, value) in headers {
            let text = String::from_utf8_lossy(value.as_bytes());
            let refused = if is_credential(name) {
                let expected = self.configured()
                    || (self.purpose == HttpPurpose::ModelDownload && *name == AUTHORIZATION);
                !expected || !self.vault.may_receive(&text, origin)
            } else {
                self.holds_secret(&text)
            };
            if refused {
                return Err(Refusal::Secret);
            }
        }
        Ok(())
    }

    /// The content without its secrets, or nothing when it holds none.
    fn content(&self, content: &[u8]) -> Result<Option<(Vec<u8>, usize)>, Refusal> {
        if let Ok(mut value) = serde_json::from_slice::<Value>(content) {
            let count = self.walk(&mut value);
            if count > 0 && self.purpose != HttpPurpose::ModelProvider {
                return Err(Refusal::Secret);
            }
            if count == 0 && !self.holds_secret(&String::from_utf8_lossy(content)) {
                return Ok(None);
            }
            // WHY: a field that is given twice hides its first value from the parsed content.
            return Ok(Some((value.to_string().into_bytes(), count)));
        }
        // WHY: text in a two-byte encoding is plain text with zero bytes in between.
        let dense: Vec<u8> = content.iter().copied().filter(|byte| *byte != 0).collect();
        let text = String::from_utf8_lossy(&dense);
        if self.holds_secret(&text) || (text.contains('%') && self.holds_secret(&decoded(&text))) {
            return Err(Refusal::Secret);
        }
        Ok(None)
    }

    fn walk(&self, value: &mut Value) -> usize {
        match value {
            Value::String(text) => self.clean(text).map_or(0, |(cleaned, count)| {
                *text = cleaned;
                count
            }),
            Value::Array(items) => items.iter_mut().map(|item| self.walk(item)).sum(),
            Value::Object(fields) => {
                let mut count = 0;
                let entries = std::mem::take(fields);
                for (mut name, mut item) in entries {
                    match &mut item {
                        Value::String(text) if names_secret(&name) && is_secret_value(text) => {
                            REDACTION.clone_into(text);
                            count += 1;
                        }
                        item => count += self.walk(item),
                    }
                    if let Some((cleaned, found)) = self.clean(&name) {
                        name = cleaned;
                        count += found;
                    }
                    fields.insert(name, item);
                }
                count
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => 0,
        }
    }

    fn clean(&self, text: &str) -> Option<(String, usize)> {
        if text.len() < SHORTEST_SECRET {
            return None;
        }
        if text.trim_start().starts_with(['{', '[']) {
            if let Ok(mut inner) = serde_json::from_str::<Value>(text) {
                let count = self.walk(&mut inner);
                if count > 0 {
                    return Some((inner.to_string(), count));
                }
            }
        }
        if !self.holds_secret(text) {
            return None;
        }
        let known = self.vault.redacted(text);
        Some((redact_secret_text(&known), 1))
    }
}

/// Whether the shared secret patterns match, apart from what they put in place.
fn looks_secret(text: &str) -> bool {
    let unmarked;
    let text = if text.contains(REDACTION) {
        unmarked = text.replace(REDACTION, "-");
        &unmarked
    } else {
        text
    };
    detect_sensitive_findings(text)
        .iter()
        .any(|finding| finding.category == "secret")
}

fn is_secret_value(text: &str) -> bool {
    text.len() >= SHORTEST_SECRET && !text.contains(char::is_whitespace) && text != REDACTION
}

/// Whether a field of this name holds a secret, and not a count or a cursor.
fn names_secret(name: &str) -> bool {
    let plain: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let ends = [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "apikey",
        "secretkey",
        "privatekey",
        "accesskey",
        "authorization",
        "accesstoken",
        "refreshtoken",
        "authtoken",
        "bearertoken",
        "sessiontoken",
        "apitoken",
        "bottoken",
        "idtoken",
    ];
    plain == "token" || ends.iter().any(|end| plain.ends_with(end))
}

fn is_credential(name: &HeaderName) -> bool {
    *name == AUTHORIZATION
        || *name == COOKIE
        || names_secret(name.as_str())
        || name.as_str().ends_with("-token")
}

/// Undoes percent-encoding once.
fn decoded(text: &str) -> String {
    let digit = |byte: Option<&u8>| byte.and_then(|b| char::from(*b).to_digit(16));
    let bytes = text.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let pair = (*byte == b'%')
            .then(|| digit(bytes.get(at + 1)).zip(digit(bytes.get(at + 2))))
            .flatten()
            .and_then(|(high, low)| u8::try_from(high * 16 + low).ok());
        plain.push(pair.unwrap_or(*byte));
        at += if pair.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&plain).into_owned()
}

#[cfg(test)]
mod tests;
