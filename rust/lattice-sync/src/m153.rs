use crate::{m152::*, *};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Edit {
    pub document: Id,
    #[serde(with = "clock")]
    pub clock: BTreeMap<Id, u64>,
    pub value: Vec<u8>,
}
impl Edit {
    fn covers(&self, b: &Self) -> bool {
        b.clock.iter().all(|(k, v)| self.clock.get(k) >= Some(v))
    }
    pub fn encrypt(&self, workspace: Id, key: &Id) -> Result<Envelope> {
        seal(
            key,
            &workspace,
            &serde_json::to_vec(self).map_err(|_| Error::Invalid)?,
        )
    }
}
pub trait GraphWriter {
    fn commit_heads_and_review(&mut self, doc: Id, heads: &[Edit], review: bool) -> Result<()>;
}
#[derive(Default)]
pub struct Replica(BTreeMap<Id, Vec<Edit>>);
impl Replica {
    pub fn receive(
        &mut self,
        workspace: Id,
        key: &Id,
        e: &Envelope,
        w: &mut impl GraphWriter,
    ) -> Result<()> {
        let op = serde_json::from_slice(&open(key, &workspace, e)?).map_err(|_| Error::Invalid)?;
        self.merge(op, w)
    }
    pub fn merge(&mut self, op: Edit, w: &mut impl GraphWriter) -> Result<()> {
        if op.clock.is_empty() || op.clock.values().any(|v| *v == 0) {
            return Err(Error::Invalid);
        }
        let doc = op.document;
        let mut heads = self.0.get(&doc).cloned().unwrap_or_default();
        for h in &heads {
            if h.covers(&op) && (!op.covers(h) || op == *h) {
                return Ok(());
            }
        }
        heads.retain(|h| !op.covers(h) || h.covers(&op));
        heads.push(op);
        heads.sort_by(|a, b| a.clock.cmp(&b.clock).then_with(|| a.value.cmp(&b.value)));
        w.commit_heads_and_review(doc, &heads, heads.len() > 1)?;
        self.0.insert(doc, heads);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        struct W(bool);
        impl GraphWriter for W {
            fn commit_heads_and_review(&mut self, _: Id, _: &[Edit], r: bool) -> Result<()> {
                self.0 = r;
                Ok(())
            }
        }
        let mut w = W(false);
        let mut a = Replica::default();
        let mut b = Replica::default();
        let op = |i| Edit {
            document: [0; 32],
            clock: BTreeMap::from([([i; 32], 1)]),
            value: vec![i],
        };
        for i in 1..=2 {
            a.merge(op(i), &mut w).unwrap();
            b.merge(op(3 - i), &mut w).unwrap()
        }
        assert!(w.0);
        assert_eq!(a.0, b.0);
        assert_eq!(a.0[&[0; 32]].len(), 2);
    }
}

mod clock {
    use super::*;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(
        c: &BTreeMap<Id, u64>,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        c.iter().collect::<Vec<_>>().serialize(s)
    }
    pub fn deserialize<'a, D: Deserializer<'a>>(
        d: D,
    ) -> std::result::Result<BTreeMap<Id, u64>, D::Error> {
        let entries = Vec::<(Id, u64)>::deserialize(d)?;
        let n = entries.len();
        let c: BTreeMap<_, _> = entries.into_iter().collect();
        if c.len() != n {
            return Err(serde::de::Error::custom("duplicate actor"));
        }
        Ok(c)
    }
}

#[derive(Default)]
pub struct OperationLog {
    replica: Replica,
    entries: BTreeMap<Id, Envelope>,
}
impl OperationLog {
    pub fn heads(&self, doc: &Id) -> &[Edit] {
        self.replica.0.get(doc).map_or(&[], Vec::as_slice)
    }
    pub fn entries(&self) -> impl Iterator<Item = &Envelope> {
        self.entries.values()
    }
    pub fn restore(
        bytes: &[u8],
        workspace: Id,
        key: &Id,
        w: &mut impl GraphWriter,
    ) -> Result<Self> {
        let mut log = Self::default();
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            let record = match serde_json::from_slice(line) {
                Err(e) if e.is_eof() && !line.ends_with(b"\n") => break,
                result => result.map_err(|_| Error::Invalid)?,
            };
            log.ingest(record, workspace, key, &mut std::io::sink(), w)?;
        }
        Ok(log)
    }
    pub fn ingest(
        &mut self,
        e: Envelope,
        workspace: Id,
        key: &Id,
        journal: &mut impl std::io::Write,
        w: &mut impl GraphWriter,
    ) -> Result<()> {
        let raw = open(key, &workspace, &e)?;
        let op: Edit = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
        if op.clock.is_empty() || op.clock.values().any(|v| *v == 0) {
            return Err(Error::Invalid);
        }
        let id = Id::from(Sha256::digest(
            serde_json::to_vec(&op).map_err(|_| Error::Invalid)?,
        ));
        if self.entries.contains_key(&id) {
            return Ok(());
        }
        let mut record = serde_json::to_vec(&e).map_err(|_| Error::Invalid)?;
        record.push(b'\n');
        journal
            .write_all(&record)
            .and_then(|()| journal.flush())
            .map_err(|_| Error::Invalid)?;
        self.replica.merge(op, w)?;
        self.entries.insert(id, e);
        Ok(())
    }
}
#[test]
fn encrypted_replay() {
    struct Writer;
    impl GraphWriter for Writer {
        fn commit_heads_and_review(&mut self, _: Id, h: &[Edit], r: bool) -> Result<()> {
            assert_eq!(r, h.len() > 1);
            Ok(())
        }
    }
    let key = [5; 32];
    let doc = [6; 32];
    let ops = [(1, 1), (2, 1), (1, 2)];
    let mut expected = None;
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut log = OperationLog::default();
        let mut disk = Vec::new();
        for i in order.into_iter().chain([0]) {
            let (actor, t) = ops[i];
            let op = Edit {
                document: doc,
                clock: BTreeMap::from([([actor; 32], t)]),
                value: b"private".to_vec(),
            };
            log.ingest(
                op.encrypt(doc, &key).unwrap(),
                doc,
                &key,
                &mut disk,
                &mut Writer,
            )
            .unwrap();
        }
        assert_eq!(log.entries().count(), 3);
        assert!(!disk.windows(7).any(|s| s == b"private"));
        assert!(OperationLog::restore(&disk, key, &key, &mut Writer).is_err());
        let mut torn = disk.clone();
        torn.extend_from_slice(b"{");
        assert_eq!(
            OperationLog::restore(&torn, doc, &key, &mut Writer)
                .unwrap()
                .entries()
                .count(),
            3
        );
        torn.extend_from_slice(b"\n");
        torn.extend_from_slice(&disk);
        assert!(OperationLog::restore(&torn, doc, &key, &mut Writer).is_err());
        let copy = OperationLog::restore(&disk, doc, &key, &mut Writer).unwrap();
        assert_eq!(copy.heads(&doc).len(), 2);
        assert_eq!(
            copy.heads(&doc),
            expected.get_or_insert_with(|| log.heads(&doc).to_vec())
        );
    }
}

pub struct DiskGraph(pub std::path::PathBuf);
type Heads = Vec<(Id, Vec<Edit>, bool)>;
impl GraphWriter for DiskGraph {
    fn commit_heads_and_review(&mut self, doc: Id, heads: &[Edit], review: bool) -> Result<()> {
        disk::update(&self.0, |rows: &mut Heads| {
            rows.retain(|r| r.0 != doc);
            rows.push((doc, heads.to_vec(), review));
            Ok(())
        })
    }
}
impl DiskGraph {
    pub fn reviews(&self) -> Result<Vec<Id>> {
        let rows: Heads = disk::load(&self.0)?;
        Ok(rows
            .into_iter()
            .filter_map(|(doc, _, flag)| flag.then_some(doc))
            .collect())
    }
}
pub fn workspace_key() -> Id {
    use chacha20poly1305::{aead::OsRng, KeyInit, XChaCha20Poly1305};
    XChaCha20Poly1305::generate_key(&mut OsRng).into()
}
pub struct DiskLog(pub std::path::PathBuf);
impl DiskLog {
    pub fn sync(
        &self,
        workspace: Id,
        key: &Id,
        incoming: Vec<Envelope>,
        writer: &mut impl GraphWriter,
    ) -> Result<OperationLog> {
        disk::locked(&self.0, |records: &mut Vec<Envelope>| {
            let mut log = OperationLog::default();
            for entry in std::mem::take(records).into_iter().chain(incoming) {
                log.ingest(entry, workspace, key, &mut std::io::sink(), &mut Sink)?;
            }
            for entry in log.entries() {
                records.push(Envelope {
                    nonce: entry.nonce,
                    body: entry.body.clone(),
                })
            }
            disk::save(&self.0, records)?;
            for (doc, heads) in &log.replica.0 {
                writer.commit_heads_and_review(*doc, heads, heads.len() > 1)?
            }
            Ok(log)
        })
    }
    pub fn rotate(&self, workspace: Id, old: &Id, new: &Id) -> Result<()> {
        if old == new {
            return Err(Error::Invalid);
        }
        disk::update(&self.0, |records: &mut Vec<Envelope>| {
            for e in records {
                *e = seal(new, &workspace, &open(old, &workspace, e)?)?
            }
            Ok(())
        })
    }
}
struct Sink;
impl GraphWriter for Sink {
    fn commit_heads_and_review(&mut self, _: Id, _: &[Edit], _: bool) -> Result<()> {
        Ok(())
    }
}
#[test]
fn reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let doc = [9; 32];
    let key = workspace_key();
    let mut graph = DiskGraph(dir.path().join("graph"));
    for i in 0..8 {
        let log = DiskLog(dir.path().join(i.to_string()));
        let mut ops = vec![];
        for n in 1..=8 {
            for actor in 1..=2 {
                ops.push(Edit {
                    document: doc,
                    clock: BTreeMap::from([([actor; 32], n)]),
                    value: vec![actor],
                })
            }
        }
        ops.sort_by_cached_key(|_| workspace_key());
        for chunk in ops.chunks(4) {
            log.sync(
                doc,
                &key,
                chunk
                    .iter()
                    .map(|e| e.encrypt(doc, &key).unwrap())
                    .collect(),
                &mut graph,
            )
            .unwrap();
        }
        let new = workspace_key();
        log.rotate(doc, &key, &new).unwrap();
        assert!(log.sync(doc, &key, vec![], &mut graph).is_err());
        let state = log.sync(doc, &new, vec![], &mut graph).unwrap();
        assert_eq!(state.heads(&doc).len(), 2);
        assert!(state
            .heads(&doc)
            .iter()
            .all(|e| e.clock.values().all(|n| *n == 8)));
        assert_eq!(graph.reviews().unwrap(), [doc])
    }
}
#[test]
fn interrupted_projection_replays_every_prefix() {
    struct Cut(DiskGraph, usize);
    impl GraphWriter for Cut {
        fn commit_heads_and_review(&mut self, id: Id, h: &[Edit], r: bool) -> Result<()> {
            assert_ne!(self.1, 0, "after log");
            self.0.commit_heads_and_review(id, h, r)?;
            self.1 -= 1;
            assert_ne!(self.1, 0, "after graph write");
            Ok(())
        }
    }
    let key = workspace_key();
    let ws = [7; 32];
    for cut in 0..=3 {
        let dir = tempfile::tempdir().unwrap();
        let log = DiskLog(dir.path().join("log"));
        let mut w = Cut(DiskGraph(dir.path().join("graph")), cut);
        let mut ops = vec![];
        for d in 1..=3 {
            for a in 1..=2 {
                ops.push(
                    Edit {
                        document: [d; 32],
                        clock: BTreeMap::from([([a; 32], 1)]),
                        value: vec![a],
                    }
                    .encrypt(ws, &key)
                    .unwrap(),
                );
            }
        }
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || log.sync(ws, &key, ops, &mut w)
        ))
        .is_err());
        for _ in 0..2 {
            let restored = DiskLog(log.0.clone())
                .sync(ws, &key, vec![], &mut w.0)
                .unwrap();
            let rows: Heads = disk::load(&w.0 .0).unwrap();
            assert_eq!(rows.len(), 3);
            for (doc, h, r) in rows {
                assert!(r);
                assert_eq!(h, restored.heads(&doc));
                assert_eq!(h.len(), 2)
            }
        }
    }
}
