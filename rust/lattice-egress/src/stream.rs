//! Streams that are not HTTP: mail, message brokers and plain TLS.
//!
//! The process that owns the connection also encrypts it and signs in, so that whoever asked for
//! the stream never holds the password. An address with `http` is spoken to in plain text, which
//! the rules allow only on this machine and the local network.

mod mqtt;
mod sign_in;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::TlsConnector;

use crate::dial;
use crate::fault::{Fault, FaultKind};
use crate::policy::Reach;

pub(crate) use sign_in::SignIn;

const OPEN_LIMIT: Duration = Duration::from_secs(30);
const IMAP_PLAIN: u16 = 143;
const MQTT_PLAIN: u16 = 1883;
const SMTP_PLAIN: [u16; 2] = [25, 587];

/// What is spoken on a stream before its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StreamProtocol {
    Tls,
    /// The stream is handed on after the sign-in.
    Imap,
    /// The stream is handed on after the greeting and the sign-in.
    Smtp,
    /// The sign-in is added to the first packet.
    Mqtt,
}

impl StreamProtocol {
    /// Whether the connection starts in plain text and is encrypted by a command.
    fn upgrades(self, port: u16) -> bool {
        match self {
            Self::Imap => port == IMAP_PLAIN,
            Self::Smtp => SMTP_PLAIN.contains(&port),
            Self::Tls | Self::Mqtt => false,
        }
    }

    /// The address of `host:port` as the rules of this crate read it.
    ///
    /// Everything is encrypted except on this machine, and to a broker on the local network at
    /// the port that brokers use without encryption.
    pub fn url(self, address: &str) -> Option<Url> {
        let secure = Url::parse(&format!("https://{address}")).ok()?;
        let bare = secure.username().is_empty()
            && secure.password().is_none()
            && secure.path() == "/"
            && secure.query().is_none()
            && secure.fragment().is_none()
            && !address.ends_with(['/', '?', '#']);
        let port = secure.port_or_known_default()?;
        let plain = match Reach::of_url(&secure) {
            Reach::Loopback => self != Self::Tls,
            Reach::LocalNetwork => self == Self::Mqtt && port == MQTT_PLAIN,
            Reach::Internet => false,
        };
        let url = if plain {
            Url::parse(&format!("http://{address}")).ok()?
        } else {
            secure
        };
        bare.then_some(url)
    }
}

pub(crate) trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Duplex for T {}

/// Connects, encrypts and signs in.
pub(crate) async fn open(
    url: &Url,
    protocol: StreamProtocol,
    sign_in: Option<SignIn>,
) -> Result<Box<dyn Duplex>, Fault> {
    let encrypted = url.scheme() == "https";
    if !encrypted && sign_in.is_some() && Reach::of_url(url) != Reach::Loopback {
        return Err(Fault::new(
            FaultKind::Credential,
            "a password is not sent without encryption",
        ));
    }
    let work = async {
        let mut stream = dial::connect(url, OPEN_LIMIT).await?;
        let upgrades = encrypted && protocol.upgrades(url.port_or_known_default().unwrap_or(0));
        if upgrades {
            sign_in::start_tls(&mut stream, protocol).await?;
        }
        if encrypted {
            let mut stream = secure(stream, url, config()?).await?;
            sign_in::begin(&mut stream, protocol, sign_in.as_ref(), !upgrades).await?;
            return Ok(finished(stream, protocol, sign_in));
        }
        sign_in::begin(&mut stream, protocol, sign_in.as_ref(), true).await?;
        Ok(finished(stream, protocol, sign_in))
    };
    tokio::time::timeout(OPEN_LIMIT, work)
        .await
        .map_err(|_| Fault::new(FaultKind::Timeout, "the server did not answer"))?
}

fn finished(
    stream: impl Duplex + 'static,
    protocol: StreamProtocol,
    sign_in: Option<SignIn>,
) -> Box<dyn Duplex> {
    match sign_in {
        Some(sign_in) if protocol == StreamProtocol::Mqtt => {
            Box::new(mqtt::Joining::new(stream, sign_in))
        }
        _ => Box::new(stream),
    }
}

async fn secure<S: Duplex>(
    stream: S,
    url: &Url,
    config: Arc<ClientConfig>,
) -> Result<tokio_rustls::client::TlsStream<S>, Fault> {
    let failed = |detail: String| Fault::new(FaultKind::Connect, detail);
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let name = ServerName::try_from(host.to_owned()).map_err(|error| failed(error.to_string()))?;
    TlsConnector::from(config)
        .connect(name, stream)
        .await
        .map_err(|error| failed(error.to_string()))
}

/// Trusts what the system trusts.
fn config() -> Result<Arc<ClientConfig>, Fault> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    let failed =
        |error: tokio_rustls::rustls::Error| Fault::new(FaultKind::Connect, error.to_string());
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(failed)?;
    let config = rustls_platform_verifier::BuilderVerifierExt::with_platform_verifier(builder)
        .map_err(failed)?
        .with_no_client_auth();
    Ok(Arc::clone(CONFIG.get_or_init(|| Arc::new(config))))
}

#[cfg(test)]
mod tests;
