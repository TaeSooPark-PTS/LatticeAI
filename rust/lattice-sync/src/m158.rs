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
fn validate(d: &Delta) -> Result<()> {
    let mut clocks = std::collections::BTreeMap::new();
    for edit in &d.edits {
        if edit.clock.is_empty() || edit.clock.values().any(|v| *v == 0) {
            return Err(Error::Invalid);
        }
        if clocks
            .insert((edit.document, &edit.clock), &edit.value)
            .is_some_and(|old| old != &edit.value)
        {
            return Err(Error::Conflict);
        }
    }
    let mut ids = BTreeSet::new();
    if d.blobs
        .iter()
        .any(|(id, b)| !ids.insert(id) || Id::from(Sha256::digest(b)) != *id)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
pub fn export(d: &Delta, key: &Id, device: &impl HardwareKey) -> Result<Vec<u8>> {
    validate(d)?;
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
    validate(&d)?;
    if lineage != d.lineage {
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
            fn check_conflicts_and_commit_once(&mut self, _: Id, d: Delta) -> Result<()> {
                assert_eq!(d.edits[0].value, b"offline");
                assert_eq!(d.blobs[0].1, b"blob");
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
                edits: vec![Edit {
                    document: key,
                    clock: std::collections::BTreeMap::from([(key, 1)]),
                    value: b"offline".to_vec(),
                }],
                blobs: vec![(Sha256::digest(b"blob").into(), b"blob".to_vec())],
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
#[test]
fn reject_conflicting_pack() {
    let mut edit = Edit {
        document: [1; 32],
        clock: std::collections::BTreeMap::from([([2; 32], 1)]),
        value: vec![1],
    };
    let mut d = Delta {
        lineage: [3; 32],
        edits: vec![edit.clone()],
        blobs: vec![],
    };
    edit.value = vec![2];
    d.edits.push(edit);
    assert_eq!(validate(&d), Err(Error::Conflict));
    d.edits.pop();
    d.blobs.push(([4; 32], vec![5]));
    assert_eq!(validate(&d), Err(Error::Invalid));
}

pub struct DiskImporter(pub std::path::PathBuf);
type Archive = Vec<(Id, Delta)>;
impl Importer for DiskImporter {
    fn check_conflicts_and_commit_once(&mut self, id: Id, d: Delta) -> Result<()> {
        validate(&d)?;
        disk::update(&self.0, |packs: &mut Archive| {
            for (old, prior) in packs.iter() {
                if *old == id {
                    return Err(Error::Replay);
                }
                if prior.lineage != d.lineage {
                    return Err(Error::Invalid);
                }
                if prior.edits.iter().any(|a| {
                    d.edits.iter().any(|b| {
                        a.document == b.document && a.clock == b.clock && a.value != b.value
                    })
                }) {
                    return Err(Error::Conflict);
                }
            }
            packs.push((id, d));
            Ok(())
        })
    }
}
pub fn export_file(
    path: &std::path::Path,
    delta: &Delta,
    key: &Id,
    device: &impl HardwareKey,
) -> Result<()> {
    use std::io::Write;
    let bytes = export(delta, key, device)?;
    let mut f = tempfile::NamedTempFile::new_in(path.parent().ok_or(Error::Invalid)?)
        .map_err(|_| Error::Denied)?;
    f.write_all(&bytes)
        .and_then(|()| f.as_file().sync_all())
        .map_err(|_| Error::Denied)?;
    f.persist_noclobber(path).map_err(|_| Error::Conflict)?;
    Ok(())
}
pub fn import_file(
    path: &std::path::Path,
    peers: &Peers,
    key: &Id,
    lineage: Id,
    store: &mut impl Importer,
) -> Result<()> {
    import(
        &std::fs::read(path).map_err(|_| Error::Denied)?,
        peers,
        key,
        lineage,
        store,
    )
}
#[test]
fn disk_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.latticepack");
    let key = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
    let mut peers = Peers::default();
    peers.trusted.insert(key.public());
    let d = Delta {
        lineage: [2; 32],
        edits: vec![],
        blobs: vec![],
    };
    export_file(&path, &d, &[3; 32], &key).unwrap();
    let read = |id| {
        import_file(
            &path,
            &peers,
            &[3; 32],
            id,
            &mut DiskImporter(dir.path().join("archive")),
        )
    };
    assert_eq!(read([0; 32]), Err(Error::Invalid));
    assert_eq!(read(d.lineage), Ok(()));
    assert_eq!(read(d.lineage), Err(Error::Replay));
    let mut data = std::fs::read(&path).unwrap();
    data[70] ^= 1;
    std::fs::write(&path, data).unwrap();
    assert_eq!(read(d.lineage), Err(Error::Invalid))
}
