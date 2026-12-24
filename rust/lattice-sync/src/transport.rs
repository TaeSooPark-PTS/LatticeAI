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
    connection: Connection,
    peer: Id,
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
        let mut exporter = [0; 32];
        connection
            .export_keying_material(&mut exporter, b"EXPORTER-lattice-pair-v1", b"")
            .map_err(|_| Error::Invalid)?;
        let pairing = Pairing::start(key.public(), qr, &Binding(qr, exporter))?;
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
        Ok(Self {
            connection,
            peer: qr,
        })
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
#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use quinn::{
        rustls::{pki_types::PrivatePkcs8KeyDer, RootCertStore},
        ClientConfig, Endpoint, ServerConfig,
    };
    #[tokio::test]
    async fn loopback() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = cert.cert.der().clone();
        let mut roots = RootCertStore::empty();
        roots.add(der.clone()).unwrap();
        let config = ServerConfig::with_single_cert(
            vec![der],
            PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )
        .unwrap();
        let addr = "127.0.0.1:0".parse().unwrap();
        let server = Endpoint::server(config, addr).unwrap();
        let mut client = Endpoint::client(addr).unwrap();
        client
            .set_default_client_config(ClientConfig::with_root_certificates(roots.into()).unwrap());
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
        pa.revoke(kb.public());
        assert!(s.send(&pa, b"test").await.is_err());
        assert!(Session::connect(a, &ka, kb.public(), &mut pa, |_| true)
            .await
            .is_err());
    }
}
