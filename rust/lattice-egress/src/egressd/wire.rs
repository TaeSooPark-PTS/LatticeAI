//! What the host and the daemon say to each other.
//!
//! Every message is one length-prefixed JSON frame. A frame that announces
//! content is followed by that many raw bytes.

use std::fmt;
use std::io::{self, Read};
use std::time::Duration;

use lattice_ipc_proto::{encode_frame, MAX_FRAME_BYTES};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Request, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::credentials::Credential;
use crate::fault::{Fault, FaultKind};
use crate::http_client::Shape;
use crate::permit::{EgressPermit, PermitTerms};

pub(super) const PROTOCOL: u32 = 2;

/// The most content that follows one frame.
pub(super) const CHUNK_BYTES: usize = 64 * 1024;

/// How many chunks of one stream may be on their way unread.
pub(super) const WINDOW: usize = 16;

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum ToDaemon {
    Hello {
        protocol: u32,
        terms: PermitTerms,
    },
    Keep(Credential),
    Open(Box<Opening>),
    /// Content of a request; `len` raw bytes follow.
    Up {
        id: u64,
        len: usize,
    },
    UpEnd {
        id: u64,
    },
    /// A later permit for a stream that is still open.
    Renew {
        id: u64,
        clock_ms: u64,
        permit: EgressPermit,
    },
    /// The host took this many chunks of a response.
    Took {
        id: u64,
        chunks: usize,
    },
    Close {
        id: u64,
    },
    Revoke,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Opening {
    pub(super) id: u64,
    pub(super) clock_ms: u64,
    pub(super) permit: EgressPermit,
    pub(super) head: Head,
    pub(super) content: Content,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Content {
    None,
    Sized(u64),
    Stream,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum FromDaemon {
    Ready {
        protocol: u32,
        pid: u32,
    },
    Answer(Box<Answer>),
    /// Content of a response; `len` raw bytes follow.
    Down {
        id: u64,
        len: usize,
    },
    End {
        id: u64,
    },
    Failed {
        id: u64,
        fault: Fault,
    },
    /// The daemon took this many chunks of a request.
    Took {
        id: u64,
        chunks: usize,
    },
    /// Every connection is closed.
    Revoked {
        closed: usize,
    },
}

/// The head of a response.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Answer {
    pub(super) id: u64,
    pub(super) status: u16,
    pub(super) url: String,
    pub(super) headers: Fields,
    pub(super) length: Option<u64>,
}

/// The head of a request.
#[derive(Serialize, Deserialize)]
pub(super) struct Head {
    pub(super) shape: Shape,
    method: String,
    url: String,
    headers: Fields,
    timeout: Option<Duration>,
    pub(super) credential: Option<String>,
}

impl fmt::Debug for Head {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Head")
            .field("purpose", &self.shape.purpose)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl Head {
    pub(super) fn of(shape: &Shape, request: &Request, credential: Option<&str>) -> Self {
        Self {
            shape: shape.clone(),
            method: request.method().to_string(),
            url: request.url().to_string(),
            headers: Fields::of(request.headers()),
            timeout: request.timeout().copied(),
            credential: credential.map(str::to_owned),
        }
    }

    pub(super) fn request(&self) -> Result<Request, Fault> {
        let broken = || Fault::new(FaultKind::Protocol, "the request head is not valid");
        let method = Method::from_bytes(self.method.as_bytes()).map_err(|_| broken())?;
        let url = Url::parse(&self.url).map_err(|_| broken())?;
        let mut request = Request::new(method, url);
        *request.headers_mut() = self.headers.map().ok_or_else(broken)?;
        *request.timeout_mut() = self.timeout;
        Ok(request)
    }
}

/// Header fields, with each byte of a value as one character.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Fields(Vec<(String, String)>);

impl fmt::Debug for Fields {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} fields", self.0.len())
    }
}

impl Fields {
    pub(super) fn of(headers: &HeaderMap) -> Self {
        Self(
            headers
                .iter()
                .map(|(name, value)| {
                    let text = value.as_bytes().iter().copied().map(char::from).collect();
                    (name.as_str().to_owned(), text)
                })
                .collect(),
        )
    }

    pub(super) fn map(&self) -> Option<HeaderMap> {
        let mut headers = HeaderMap::with_capacity(self.0.len());
        for (name, text) in &self.0 {
            let value: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
            headers.append(
                HeaderName::from_bytes(name.as_bytes()).ok()?,
                HeaderValue::from_bytes(&value?).ok()?,
            );
        }
        Some(headers)
    }
}

pub(crate) fn broken(detail: impl fmt::Display) -> Fault {
    Fault::new(FaultKind::Protocol, detail.to_string())
}

/// One frame and the content that belongs to it, ready to be written at once.
pub(super) fn packet<T: Serialize>(frame: &T, content: &[u8]) -> Result<Vec<u8>, Fault> {
    let mut packet = encode_frame(frame).map_err(broken)?;
    packet.extend_from_slice(content);
    Ok(packet)
}

/// Reads one frame, or nothing at the end of the input.
pub(super) fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> Result<Option<T>, Fault> {
    let mut header = [0u8; 4];
    match input.read_exact(&mut header) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(broken(error)),
    }
    let length = usize::try_from(u32::from_be_bytes(header)).unwrap_or(usize::MAX);
    if length > MAX_FRAME_BYTES {
        return Err(broken("the frame is too long"));
    }
    let mut body = vec![0u8; length];
    input.read_exact(&mut body).map_err(broken)?;
    serde_json::from_slice(&body).map(Some).map_err(broken)
}

/// Refuses content that is longer than one frame may announce.
pub(super) fn chunk_length(len: usize) -> Result<usize, Fault> {
    if len > CHUNK_BYTES {
        return Err(broken("the content of a frame is too long"));
    }
    Ok(len)
}
