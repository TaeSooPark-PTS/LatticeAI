//! Where a connection may go, what it may send and how much.
//!
//! The rules are static: a [`HttpPurpose`] names its hosts, whether it may
//! write, and its largest body. A client cannot loosen them; it can only add
//! the origin that the operator configured for it.

use std::fmt;
use std::net::IpAddr;

use reqwest::{Method, Url};

use crate::http_client::HttpPurpose;

const MIB: u64 = 1024 * 1024;

/// How far a host is from this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    Loopback,
    LocalNetwork,
    Internet,
}

impl Reach {
    /// Judges a host by its address, or by its name when it is not an address.
    ///
    /// A name with no dot and the reserved local suffixes stay on the local
    /// network. Every other name counts as the internet.
    pub fn of_host(host: &str) -> Self {
        let bare = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if let Ok(address) = bare.parse::<IpAddr>() {
            return Self::of_address(address.to_canonical());
        }
        if bare == "localhost" || bare.ends_with(".localhost") {
            return Self::Loopback;
        }
        let local = [".local", ".internal", ".lan", ".home.arpa"]
            .iter()
            .any(|suffix| bare.ends_with(suffix));
        if local || (!bare.is_empty() && !bare.contains('.')) {
            Self::LocalNetwork
        } else {
            Self::Internet
        }
    }

    pub fn of_address(address: IpAddr) -> Self {
        let local = match address {
            // WHY: a connection to the unspecified address ends on this machine.
            _ if address.is_unspecified() => true,
            IpAddr::V4(v4) => {
                let shared = v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 0x40;
                v4.is_private() || v4.is_link_local() || shared
            }
            IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
        };
        if address.is_loopback() {
            Self::Loopback
        } else if local {
            Self::LocalNetwork
        } else {
            Self::Internet
        }
    }

    pub fn of_url(url: &Url) -> Self {
        url.host_str().map_or(Self::Internet, Self::of_host)
    }
}

/// Which hosts a purpose may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hosts {
    /// This machine only.
    Loopback,
    /// This machine and the local network. The internet is never reached.
    Nearby,
    /// This machine and the origins that the operator configured.
    Configured,
    /// Any host, for requests that carry nothing of the user's.
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub hosts: Hosts,
    pub writes: bool,
    pub max_body: u64,
    /// Whether a host outside the local network must be reached over TLS.
    pub tls_outside: bool,
}

impl Rule {
    pub fn of(purpose: HttpPurpose) -> Self {
        let sends = |hosts, mebibytes| Self {
            hosts,
            writes: true,
            max_body: mebibytes * MIB,
            tls_outside: true,
        };
        match purpose {
            HttpPurpose::LocalWorker => sends(Hosts::Configured, 1024),
            HttpPurpose::LocalService => Self {
                tls_outside: false,
                ..sends(Hosts::Configured, 1024)
            },
            HttpPurpose::LocalBridge => sends(Hosts::Loopback, 8),
            HttpPurpose::ModelProvider | HttpPurpose::ChildProgram => sends(Hosts::Configured, 64),
            HttpPurpose::McpServer | HttpPurpose::Pack | HttpPurpose::PackStream => {
                sends(Hosts::Configured, 16)
            }
            HttpPurpose::PairedDevice => sends(Hosts::Nearby, 1),
            HttpPurpose::DeviceRelay => sends(Hosts::Configured, 1),
            HttpPurpose::AuditCollector => sends(Hosts::Configured, 8),
            HttpPurpose::WebFetch => Self {
                hosts: Hosts::Any,
                writes: false,
                max_body: 0,
                tls_outside: false,
            },
            HttpPurpose::ModelDownload => Self {
                hosts: Hosts::Any,
                writes: false,
                max_body: 0,
                tls_outside: true,
            },
        }
    }
}

/// The part of a request that the policy judges.
#[derive(Debug, Clone, Copy)]
pub struct Outgoing<'a> {
    pub purpose: HttpPurpose,
    pub method: &'a Method,
    pub url: &'a Url,
    /// `None` when the body is a stream of unknown length.
    pub body_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Host,
    LocalOnly,
    Method,
    PlainText,
    BodySize,
    UnknownBodySize,
    /// The address, a header or the content holds a secret.
    Secret,
    /// The content is encoded or streamed, so it cannot be searched for secrets.
    Unscannable,
    /// Private data would leave together with input that nobody vouches for.
    TaintedPrivate,
    /// The record of the request could not be kept.
    Unrecorded,
    /// The signed policy of the user's organization forbids it.
    Organization,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressDenied {
    pub purpose: HttpPurpose,
    pub host: String,
    pub refusal: Refusal,
}

impl fmt::Display for EgressDenied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self.refusal {
            Refusal::Host => "the host is not approved for this purpose",
            Refusal::LocalOnly => "only this machine may be reached",
            Refusal::Method => "this purpose may only read",
            Refusal::PlainText => "a host outside the local network needs https",
            Refusal::BodySize => "the body is larger than this purpose allows",
            Refusal::UnknownBodySize => "the size of the body is not known",
            Refusal::Secret => "it holds a secret",
            Refusal::Unscannable => "its content cannot be searched for secrets",
            Refusal::TaintedPrivate => "it joins private data with untrusted input",
            Refusal::Unrecorded => "it could not be recorded",
            Refusal::Organization => "your organization's policy forbids it",
        };
        write!(
            formatter,
            "{} request to {} was refused: {reason}",
            self.purpose.label(),
            self.host
        )
    }
}

impl std::error::Error for EgressDenied {}

/// Scheme, host and port, compared as a browser compares origins.
pub(crate) fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// Judges one request against the static rule of its purpose.
pub fn check(
    outgoing: Outgoing<'_>,
    configured: &[String],
    local_only: bool,
) -> Result<(), EgressDenied> {
    let rule = Rule::of(outgoing.purpose);
    let reach = Reach::of_url(outgoing.url);
    let refuse = |refusal| {
        Err(EgressDenied {
            purpose: outgoing.purpose,
            host: outgoing.url.host_str().unwrap_or("no host").to_owned(),
            refusal,
        })
    };
    if reach != Reach::Loopback {
        if local_only {
            return refuse(Refusal::LocalOnly);
        }
        let approved = match rule.hosts {
            Hosts::Loopback => false,
            Hosts::Nearby => reach == Reach::LocalNetwork,
            Hosts::Configured => configured.contains(&origin(outgoing.url)),
            Hosts::Any => true,
        };
        if !approved {
            return refuse(Refusal::Host);
        }
        if rule.tls_outside && reach == Reach::Internet && outgoing.url.scheme() != "https" {
            return refuse(Refusal::PlainText);
        }
    }
    let reads = matches!(*outgoing.method, Method::GET | Method::HEAD);
    let may_tunnel = matches!(
        outgoing.purpose,
        HttpPurpose::ChildProgram | HttpPurpose::DeviceRelay | HttpPurpose::PackStream
    );
    let tunnels = *outgoing.method == Method::CONNECT;
    if (!rule.writes && !reads) || (tunnels && !may_tunnel) {
        return refuse(Refusal::Method);
    }
    match outgoing.body_bytes {
        Some(bytes) if bytes > rule.max_body => refuse(Refusal::BodySize),
        None if reach == Reach::Internet || !rule.writes => refuse(Refusal::UnknownBodySize),
        _ => Ok(()),
    }
}

/// Whether a redirect may be followed.
///
/// A purpose that sends the user's content stays on the origin it was sent to,
/// so that a server cannot forward the content elsewhere.
pub(crate) fn may_follow(purpose: HttpPurpose, from: &Url, to: &Url, local_only: bool) -> bool {
    let rule = Rule::of(purpose);
    let reach = Reach::of_url(to);
    if local_only && reach != Reach::Loopback {
        return false;
    }
    match rule.hosts {
        Hosts::Loopback => reach == Reach::Loopback,
        Hosts::Configured | Hosts::Nearby => origin(from) == origin(to),
        Hosts::Any => !rule.tls_outside || to.scheme() == "https" || reach == Reach::Loopback,
    }
}

#[cfg(test)]
mod tests;
