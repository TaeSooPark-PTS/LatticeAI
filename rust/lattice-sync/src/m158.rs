use crate::{m152::*, m153::Edit, *};
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Delta {
    pub lineage: Id,
    pub edits: Vec<Edit>,
    pub blobs: Vec<(Id, Vec<u8>)>,
}
pub trait Importer {
    fn check_conflicts_and_commit_once(&mut self, pack_id: Id, delta: Delta) -> Result<()>;
}
pub fn export(d: &Delta, key: &Id, device: &impl HardwareKey) -> Result<Vec<u8>> {
    let e = seal(
        key,
        b"latticepack.v1",
        &serde_json::to_vec(d).map_err(|_| Error::Invalid)?,
    )?;
    let mut data = [
        b"latticepack.v1".as_slice(),
        &device.public(),
        &e.nonce,
        &e.body,
    ]
    .concat();
    let sig = device.sign(&data)?;
    data.extend(sig.to_bytes());
    Ok(data)
}
pub fn import(
    data: &[u8],
    p: &Peers,
    key: &Id,
    lineage: Id,
    store: &mut impl Importer,
) -> Result<()> {
    if data.len() < 150 || !data.starts_with(b"latticepack.v1") {
        return Err(Error::Invalid);
    }
    let (payload, s) = data.split_at(data.len() - 64);
    let peer = data[14..46].try_into().map_err(|_| Error::Invalid)?;
    p.authorize(peer)?;
    verify(
        peer,
        payload,
        &Signature::from_slice(s).map_err(|_| Error::Invalid)?,
    )?;
    let e = Envelope {
        nonce: data[46..70].try_into().map_err(|_| Error::Invalid)?,
        body: payload[70..].to_vec(),
    };
    let raw = open(key, b"latticepack.v1", &e)?;
    let d: Delta = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
    if lineage != d.lineage
        || d.blobs
            .iter()
            .any(|(id, b)| Id::from(Sha256::digest(b)) != *id)
    {
        return Err(Error::Invalid);
    }
    store.check_conflicts_and_commit_once(Sha256::digest(raw).into(), d)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        mod fixture {
            use super::*;
            use ed25519_dalek::{Signer, SigningKey};
            impl HardwareKey for SigningKey {
                fn public(&self) -> Id {
                    self.verifying_key().to_bytes()
                }
                fn sign(&self, m: &[u8]) -> Result<Signature> {
                    Ok(Signer::sign(self, m))
                }
            }
        }
        use ed25519_dalek::SigningKey;
        struct Store;
        impl Importer for Store {
            fn check_conflicts_and_commit_once(&mut self, _: Id, _: Delta) -> Result<()> {
                Ok(())
            }
        }
        let k = SigningKey::from_bytes(&[2; 32]);
        let mut p = Peers::default();
        p.trusted.insert(k.public());
        let key = [4; 32];
        let mut bytes = export(
            &Delta {
                lineage: key,
                edits: vec![],
                blobs: vec![],
            },
            &key,
            &k,
        )
        .unwrap();
        assert!(import(&bytes, &p, &key, key, &mut Store).is_ok());
        assert!(import(&bytes, &p, &key, [0; 32], &mut Store).is_err());
        bytes[78] ^= 1;
        assert!(import(&bytes, &p, &key, key, &mut Store).is_err());
    }
}
