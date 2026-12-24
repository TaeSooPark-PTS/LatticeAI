use crate::*;
use quinn::Connection;

struct Binding(Id, Id);
impl MutualQuic for Binding {
    fn authenticated_peer(&self) -> Id {
        self.0
    }
    fn tls_exporter(&self) -> Result<Id> {
        Ok(self.1)
    }
}

pub struct Session {
    pub(crate) connection: Connection,
    pub(crate) peer: Id,
}
impl Session {
    pub async fn connect(
        connection: Connection,
        key: &impl HardwareKey,
        qr: Id,
        peers: &mut Peers,
        compare: impl FnOnce(&str) -> bool,
    ) -> Result<Self> {
        if peers.revoked.contains(&qr) {
            return Err(Error::Denied);
        }
        let chain = connection
            .peer_identity()
            .and_then(|v| {
                v.downcast::<Vec<quinn::rustls::pki_types::CertificateDer<'static>>>()
                    .ok()
            })
            .ok_or(Error::Denied)?;
        let (_, cert) = x509_parser::parse_x509_certificate(chain.first().ok_or(Error::Denied)?)
            .map_err(|_| Error::Invalid)?;
        let key_info = cert.public_key();
        if key_info.algorithm.algorithm.to_id_string() != "1.3.101.112" {
            return Err(Error::Denied);
        }
        let peer: Id = key_info
            .subject_public_key
            .data
            .as_ref()
            .try_into()
            .map_err(|_| Error::Denied)?;
        let mut exporter = [0; 32];
        connection
            .export_keying_material(&mut exporter, b"EXPORTER-lattice-pair-v1", b"")
            .map_err(|_| Error::Invalid)?;
        let pairing = Pairing::start(key.public(), qr, &Binding(peer, exporter))?;
        let mut tx = connection.open_uni().await.map_err(|_| Error::Denied)?;
        tx.write_all(&pairing.proof(key)?.to_bytes())
            .await
            .map_err(|_| Error::Denied)?;
        tx.finish().map_err(|_| Error::Denied)?;
        let mut rx = connection.accept_uni().await.map_err(|_| Error::Denied)?;
        let bytes = rx.read_to_end(64).await.map_err(|_| Error::Invalid)?;
        let sig = Signature::from_slice(&bytes).map_err(|_| Error::Invalid)?;
        verify(qr, &pairing.challenge, &sig)?;
        let sas = pairing.sas();
        if !compare(&sas) {
            connection.close(1u32.into(), b"denied");
            return Err(Error::Denied);
        }
        let mut confirm = connection.open_uni().await.map_err(|_| Error::Denied)?;
        confirm.write_all(&[1]).await.map_err(|_| Error::Denied)?;
        confirm.finish().map_err(|_| Error::Denied)?;
        if connection
            .accept_uni()
            .await
            .map_err(|_| Error::Denied)?
            .read_to_end(1)
            .await
            .map_err(|_| Error::Denied)?
            != [1]
        {
            return Err(Error::Denied);
        }
        peers.pair(&pairing, &sig, &sas)?;
        Ok(Self { connection, peer })
    }
    pub async fn send(&self, peers: &Peers, data: &[u8]) -> Result<()> {
        peers.authorize(self.peer)?;
        let mut tx = self
            .connection
            .open_uni()
            .await
            .map_err(|_| Error::Denied)?;
        tx.write_all(data).await.map_err(|_| Error::Denied)?;
        tx.finish().map_err(|_| Error::Denied)
    }
    pub async fn receive(&self, peers: &Peers, max: usize) -> Result<Vec<u8>> {
        peers.authorize(self.peer)?;
        self.connection
            .accept_uni()
            .await
            .map_err(|_| Error::Denied)?
            .read_to_end(max)
            .await
            .map_err(|_| Error::Invalid)
    }
}

use quinn::rustls::{
    self,
    pki_types::{CertificateDer, PrivateKeyDer},
    RootCertStore,
};
use std::sync::Arc;
pub fn server_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    trusted: CertificateDer<'static>,
) -> Result<quinn::ServerConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(trusted).map_err(|_| Error::Invalid)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier =
        rustls::server::WebPkiClientVerifier::builder_with_provider(roots.into(), provider.clone())
            .build()
            .map_err(|_| Error::Invalid)?;
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Invalid)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
        .map_err(|_| Error::Invalid)?;
    Ok(quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(tls).map_err(|_| Error::Invalid)?,
    )))
}
pub fn client_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    trusted: CertificateDer<'static>,
) -> Result<quinn::ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(trusted).map_err(|_| Error::Invalid)?;
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|_| Error::Invalid)?
    .with_root_certificates(roots)
    .with_client_auth_cert(chain, key)
    .map_err(|_| Error::Invalid)?;
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls).map_err(|_| Error::Invalid)?,
    )))
}
#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use quinn::{rustls::pki_types::PrivatePkcs8KeyDer, Endpoint};
    #[tokio::test]
    async fn loopback() {
        use quinn::rustls;
        fn identity(
            seed: u8,
        ) -> (
            rustls::pki_types::CertificateDer<'static>,
            rustls::pki_types::PrivateKeyDer<'static>,
        ) {
            let mut der = vec![48, 46, 2, 1, 0, 48, 5, 6, 3, 43, 101, 112, 4, 34, 4, 32];
            der.extend([seed; 32]);
            let key = PrivatePkcs8KeyDer::from(der);
            let pair =
                rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&key, &rcgen::PKCS_ED25519).unwrap();
            let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
                .unwrap()
                .self_signed(&pair)
                .unwrap();
            (cert.der().clone(), key.into())
        }
        let (ca, ka) = identity(1);
        let (cb, kb) = identity(2);
        let config = server_config(vec![cb.clone()], kb, ca.clone()).unwrap();
        let client_tls = client_config(vec![ca], ka, cb).unwrap();
        let addr = "127.0.0.1:0".parse().unwrap();
        let server = Endpoint::server(config, addr).unwrap();
        let mut client = Endpoint::client(addr).unwrap();
        client.set_default_client_config(client_tls);
        let (a, b) = tokio::join!(
            client
                .connect(server.local_addr().unwrap(), "localhost")
                .unwrap(),
            async { server.accept().await.unwrap().await }
        );
        let (ka, kb) = (
            SigningKey::from_bytes(&[1; 32]),
            SigningKey::from_bytes(&[2; 32]),
        );
        let (mut pa, mut pb) = (Peers::default(), Peers::default());
        let (mut x, mut y) = (String::new(), String::new());
        let a = a.unwrap();
        assert!(Session::connect(a.clone(), &ka, [7; 32], &mut pa, |_| true)
            .await
            .is_err());
        let (s, t) = tokio::join!(
            Session::connect(a.clone(), &ka, kb.public(), &mut pa, |v| {
                x = v.into();
                true
            }),
            Session::connect(b.unwrap(), &kb, ka.public(), &mut pb, |v| {
                y = v.into();
                true
            })
        );
        let (s, t) = (s.unwrap(), t.unwrap());
        assert_eq!(x, y);
        assert_eq!(x.len(), 6);
        s.send(&pa, b"test").await.unwrap();
        assert_eq!(t.receive(&pb, 4).await.unwrap(), b"test");
        use crate::m151::*;
        let timeout = std::time::Duration::from_secs(2);
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        let (a2, b2) = tokio::join!(
            client
                .connect(server.local_addr().unwrap(), "localhost")
                .unwrap(),
            async { server.accept().await.unwrap().await }
        );
        let (s2, t2) = tokio::join!(
            Session::connect(a2.unwrap(), &ka, kb.public(), &mut pa, |_| true),
            Session::connect(b2.unwrap(), &kb, ka.public(), &mut pb, |_| true)
        );
        let (s2, t2) = (s2.unwrap(), t2.unwrap());
        let client = SessionFabric {
            receipts: Some(&receipts),
            session: &s,
            peers: &pa,
            timeout,
        };
        let worker = SessionFabric {
            receipts: None,
            session: &t,
            peers: &pb,
            timeout,
        };
        let mut job = Job {
            job_id: Job::fresh_id().unwrap(),
            payload: Payload::Embedding,
            privacy_allowed: true,
            remote_p95: 1,
            local_p95: 3,
            margin: 1,
        };
        let (_tx, rx) = tokio::sync::oneshot::channel();
        let (result, served) = tokio::join!(
            client.execute(&job, [1; 32], rx, || panic!()),
            worker.serve_one(&kb, |digest| Ok(Sha256::digest(digest).into()))
        );
        served.unwrap();
        assert_eq!(result, Ok(Sha256::digest([1; 32]).into()));
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(()).unwrap();
        assert_eq!(
            client.execute(&job, [2; 32], rx, || panic!()).await,
            Err(Error::Denied)
        );
        assert_eq!(Receipt::load(&receipts, &pa).unwrap().len(), 1);
        let (_tx, rx) = tokio::sync::oneshot::channel();
        job.job_id = Job::fresh_id().unwrap();
        let workers = [
            SessionFabric {
                session: &s2,
                timeout: std::time::Duration::from_millis(100),
                ..client
            },
            SessionFabric { ..client },
        ];
        let stalled = async {
            let (_tx, mut rx) = t2.connection.accept_bi().await.unwrap();
            assert_eq!(&rx.read_to_end(128).await.unwrap()[64..], b"input bytes");
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        };
        let (result, (), served) = tokio::join!(
            SessionFabric::reassign(&workers, &job, b"input bytes", rx),
            stalled,
            worker.serve_bytes(&kb, |input| {
                assert_eq!(input, b"input bytes");
                Ok(b"result".to_vec())
            })
        );
        assert_eq!(result, Ok(b"result".to_vec()));
        served.unwrap();
        let (_tx, rx) = tokio::sync::oneshot::channel();
        let (result, served) = tokio::join!(
            SessionFabric::reassign(&workers[1..], &job, b"input bytes", rx),
            worker.serve_bytes(&kb, |input| {
                assert_eq!(input, b"input bytes");
                Ok(b"result".to_vec())
            })
        );
        served.unwrap();
        assert_eq!(result, Err(Error::Replay));
        assert_eq!(Receipt::load(&receipts, &pa).unwrap().len(), 2);
        let (_tx, rx) = tokio::sync::oneshot::channel();
        job.job_id = Job::fresh_id().unwrap();
        let (result, served) = tokio::join!(
            SessionFabric::reassign(&workers[1..], &job, b"input bytes", rx),
            worker.serve_bytes(&kb, |_| Ok(b"result".to_vec()))
        );
        served.unwrap();
        assert_eq!(result, Ok(b"result".to_vec()));
        let mut rows = Receipt::load(&receipts, &pa).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].digest, rows[2].digest);
        assert_ne!(rows[1].job_id, rows[2].job_id);
        let altered = dir.path().join("altered");
        rows[2].job_id = Some(Job::fresh_id().unwrap());
        crate::disk::save(&altered, &rows).unwrap();
        assert!(matches!(Receipt::load(&altered, &pa), Err(Error::Invalid)));
        let (_tx, rx) = tokio::sync::oneshot::channel();
        job.job_id = Job::fresh_id().unwrap();
        let died = async {
            let (_, mut stream) = t2.connection.accept_bi().await.unwrap();
            assert_eq!(&stream.read_to_end(128).await.unwrap()[64..], b"disconnect");
            t2.connection.close(0u32.into(), b"worker stopped");
        };
        let (result, (), served) = tokio::join!(
            SessionFabric::reassign(&workers, &job, b"disconnect", rx),
            died,
            worker.serve_bytes(&kb, |input| Ok(input.to_vec()))
        );
        served.unwrap();
        assert_eq!(result, Ok(b"disconnect".to_vec()));
        let (_tx, rx) = tokio::sync::oneshot::channel();
        job.job_id = Job::fresh_id().unwrap();
        let forged = async {
            let (mut tx, mut stream) = worker.session.connection.accept_bi().await.unwrap();
            let frame = stream.read_to_end(128).await.unwrap();
            let output: Id = Sha256::digest(b"valid").into();
            let proof = kb
                .sign(&[b"lattice.receipt.v2".as_slice(), &frame[..64], &output].concat())
                .unwrap();
            tx.write_all(&proof.to_bytes()).await.unwrap();
            tx.write_all(b"modified").await.unwrap();
            tx.finish().unwrap();
        };
        let (result, ()) = tokio::join!(
            SessionFabric::reassign(&workers[1..], &job, b"tamper", rx),
            forged
        );
        assert!(result.is_err());
        assert_eq!(Receipt::load(&receipts, &pa).unwrap().len(), 4);
        let short = SessionFabric {
            timeout: std::time::Duration::from_millis(10),
            ..client
        };
        let (_tx, rx) = tokio::sync::oneshot::channel();
        assert_eq!(
            short.execute(&job, [3; 32], rx, || Ok([9; 32])).await,
            Ok([9; 32])
        );
        assert_eq!(Receipt::load(&receipts, &pa).unwrap().len(), 4);
        pa.revoke(kb.public());
        assert!(s.send(&pa, b"test").await.is_err());
        assert!(Session::connect(a, &ka, kb.public(), &mut pa, |_| true)
            .await
            .is_err());
    }
}
