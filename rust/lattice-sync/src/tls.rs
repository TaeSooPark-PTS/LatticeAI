//! Mutual TLS 1.3 between devices that know each other by their keys.
//!
//! There is no certificate authority: the certificate of a device holds its Ed25519 key, the
//! handshake proves that the other side owns that key, and a [`Gate`] decides whether the key may
//! talk to this device at all.

use std::fmt;
use std::sync::Arc;

use quinn::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use quinn::rustls::crypto::{ring, verify_tls13_signature, CryptoProvider};
use quinn::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use quinn::rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use quinn::rustls::{
    self, CertificateError, DigitallySignedStruct, DistinguishedName, PeerIncompatible,
    SignatureScheme,
};

use crate::identity::DeviceKey;
use crate::{Error, Id, Result};

/// Says whether the device with this key may finish a handshake now.
pub type Gate = Arc<dyn Fn(Id) -> bool + Send + Sync>;

const ED25519: &str = "1.3.101.112";

/// The key inside the certificate of a device.
pub(crate) fn device_of(certificate: &CertificateDer<'_>) -> Result<Id> {
    let (_, parsed) =
        x509_parser::parse_x509_certificate(certificate).map_err(|_| Error::Invalid)?;
    let key = parsed.public_key();
    if key.algorithm.algorithm.to_id_string() != ED25519 {
        return Err(Error::Denied);
    }
    key.subject_public_key
        .data
        .as_ref()
        .try_into()
        .map_err(|_| Error::Denied)
}

struct KnownDevices {
    gate: Gate,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for KnownDevices {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KnownDevices")
    }
}

impl KnownDevices {
    fn new(gate: Gate) -> Arc<Self> {
        Arc::new(Self {
            gate,
            provider: Arc::new(ring::default_provider()),
        })
    }

    fn admit(
        &self,
        certificate: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
    ) -> std::result::Result<(), rustls::Error> {
        let refused =
            || rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure);
        let device = device_of(certificate).map_err(|_| refused())?;
        if chain.is_empty() && (self.gate)(device) {
            Ok(())
        } else {
            Err(refused())
        }
    }

    fn proves(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signed, algorithms)
    }
}

fn only_tls13() -> rustls::Error {
    PeerIncompatible::Tls12NotOffered.into()
}

impl ServerCertVerifier for KnownDevices {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        self.admit(certificate, chain)
            .map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(only_tls13())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.proves(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

impl ClientCertVerifier for KnownDevices {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        certificate: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        self.admit(certificate, chain)
            .map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(only_tls13())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.proves(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

/// The side that is called. `gate` is asked again for every connection.
pub(crate) fn server(key: &DeviceKey, gate: Gate) -> Result<rustls::ServerConfig> {
    let (certificate, private) = key.certificate()?;
    let mut config =
        rustls::ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Invalid)?
            .with_client_cert_verifier(KnownDevices::new(gate))
            .with_single_cert(vec![certificate], private)
            .map_err(|_| Error::Invalid)?;
    // WHY: a resumed session would skip the certificate, and so outlive a revocation.
    config.send_tls13_tickets = 0;
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(config)
}

/// The side that calls exactly one device.
pub(crate) fn client(key: &DeviceKey, peer: Id) -> Result<rustls::ClientConfig> {
    let (certificate, private) = key.certificate()?;
    let gate: Gate = Arc::new(move |device| device == peer);
    let mut config =
        rustls::ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Invalid)?
            .dangerous()
            .with_custom_certificate_verifier(KnownDevices::new(gate))
            .with_client_auth_cert(vec![certificate], private)
            .map_err(|_| Error::Invalid)?;
    config.resumption = rustls::client::Resumption::disabled();
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(config)
}

const ALPN: &[u8] = b"lattice-sync/1";
