use crate::*;
use chacha20poly1305::{
    aead::{Aead, OsRng, Payload},
    AeadCore, KeyInit, XChaCha20Poly1305 as Cipher,
};
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Envelope {
    pub nonce: [u8; 24],
    pub body: Vec<u8>,
}
pub fn seal(key: &Id, context: &[u8], data: &[u8]) -> Result<Envelope> {
    let nonce = Cipher::generate_nonce(&mut OsRng);
    let body = Cipher::new(key.into())
        .encrypt(
            &nonce,
            Payload {
                msg: data,
                aad: context,
            },
        )
        .map_err(|_| Error::Invalid)?;
    Ok(Envelope {
        nonce: nonce.into(),
        body,
    })
}
pub fn open(key: &Id, context: &[u8], e: &Envelope) -> Result<Vec<u8>> {
    Cipher::new(key.into())
        .decrypt(
            (&e.nonce).into(),
            Payload {
                msg: &e.body,
                aad: context,
            },
        )
        .map_err(|_| Error::Invalid)
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Handoff {
    pub checkpoint: Vec<u8>,
    pub blobs: Vec<(Id, Vec<u8>)>,
}
pub trait DurableStore {
    fn verify_and_accept_once(&mut self, transfer: Handoff) -> Result<()>;
}
impl Handoff {
    pub fn export(&self, p: &Peers, recipient: Id, pair_key: &Id) -> Result<Envelope> {
        p.authorize(recipient)?;
        seal(
            pair_key,
            b"lattice.workflow.handoff.v1",
            &serde_json::to_vec(self).map_err(|_| Error::Invalid)?,
        )
    }
    pub fn resume(
        p: &Peers,
        sender: Id,
        pair_key: &Id,
        e: &Envelope,
        store: &mut impl DurableStore,
    ) -> Result<()> {
        p.authorize(sender)?;
        let t: Self = serde_json::from_slice(&open(pair_key, b"lattice.workflow.handoff.v1", e)?)
            .map_err(|_| Error::Invalid)?;
        if t.checkpoint.is_empty()
            || t.blobs
                .iter()
                .any(|(id, b)| Id::from(Sha256::digest(b)) != *id)
        {
            return Err(Error::Invalid);
        }
        store.verify_and_accept_once(t)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut e = seal(&[1; 32], b"x", b"checkpoint").unwrap();
        assert!(open(&[1; 32], b"y", &e).is_err());
        e.body[0] ^= 1;
        assert!(open(&[1; 32], b"x", &e).is_err());
    }
}

impl Handoff {
    pub fn hydrate(
        &mut self,
        required: &BTreeSet<Id>,
        mut local: impl FnMut(Id) -> Option<Vec<u8>>,
    ) -> Result<()> {
        let mut blobs = std::collections::BTreeMap::new();
        for (id, data) in &self.blobs {
            if !required.contains(id)
                || Id::from(Sha256::digest(data)) != *id
                || blobs.insert(*id, data.clone()).is_some()
            {
                return Err(Error::Invalid);
            }
        }
        for id in required {
            if let std::collections::btree_map::Entry::Vacant(e) = blobs.entry(*id) {
                let data = local(*id).ok_or(Error::Invalid)?;
                if Id::from(Sha256::digest(&data)) != *id {
                    return Err(Error::Invalid);
                }
                e.insert(data);
            }
        }
        self.blobs = blobs.into_iter().collect();
        Ok(())
    }
}
#[test]
fn incremental() {
    let mut h = Handoff {
        checkpoint: vec![1],
        blobs: vec![],
    };
    let required = BTreeSet::from([Sha256::digest(b"local").into()]);
    assert!(h.hydrate(&required, |_| None).is_err());
    assert!(h.hydrate(&required, |_| Some(vec![1])).is_err());
    h.hydrate(&required, |_| Some(b"local".to_vec())).unwrap();
    struct Store(bool);
    impl DurableStore for Store {
        fn verify_and_accept_once(&mut self, t: Handoff) -> Result<()> {
            if self.0 {
                return Err(Error::Replay);
            }
            assert_eq!(t.blobs[0].1, b"local");
            self.0 = true;
            Ok(())
        }
    }
    let mut p = Peers::default();
    let id = [1; 32];
    p.trusted.insert(id);
    let e = h.export(&p, id, &id).unwrap();
    let mut store = Store(false);
    Handoff::resume(&p, id, &id, &e, &mut store).unwrap();
    assert_eq!(
        Handoff::resume(&p, id, &id, &e, &mut store),
        Err(Error::Replay)
    );
}

pub struct DiskStore(pub std::path::PathBuf);
type Queue = Vec<(Id, Handoff, bool)>;
impl DurableStore for DiskStore {
    fn verify_and_accept_once(&mut self, mut transfer: Handoff) -> Result<()> {
        transfer.blobs.sort_by_key(|v| v.0);
        if transfer.checkpoint.is_empty()
            || transfer.blobs.windows(2).any(|w| w[0].0 == w[1].0)
            || transfer
                .blobs
                .iter()
                .any(|(id, b)| Id::from(Sha256::digest(b)) != *id)
        {
            return Err(Error::Invalid);
        }
        let id = Id::from(Sha256::digest(&transfer.checkpoint));
        disk::update(&self.0, |q: &mut Queue| {
            if q.iter().any(|v| v.0 == id) {
                return Err(Error::Replay);
            }
            q.push((id, transfer, false));
            Ok(())
        })
    }
}
impl DiskStore {
    pub fn resume_next(&self, execute: impl FnOnce(Id, &Handoff) -> Result<()>) -> Result<bool> {
        disk::update(&self.0, |q: &mut Queue| {
            let Some((id, h, done)) = q.iter_mut().find(|v| !v.2) else {
                return Ok(false);
            };
            execute(*id, h)?;
            *done = true;
            Ok(true)
        })
    }
}
#[test]
fn disk_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue");
    let h = || Handoff {
        checkpoint: vec![4],
        blobs: vec![],
    };
    DiskStore(path.clone()).verify_and_accept_once(h()).unwrap();
    assert_eq!(
        DiskStore(path.clone()).verify_and_accept_once(h()),
        Err(Error::Replay)
    );
    assert_eq!(
        DiskStore(path.clone()).resume_next(|_, v| {
            assert_eq!(v.checkpoint, [4]);
            Ok(())
        }),
        Ok(true)
    );
    assert_eq!(DiskStore(path).resume_next(|_, _| panic!()), Ok(false))
}
