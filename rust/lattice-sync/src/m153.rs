use crate::{m152::*, *};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Edit {
    pub document: Id,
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
            if h.covers(&op) {
                return if op.covers(h) && op != *h {
                    Err(Error::Conflict)
                } else {
                    Ok(())
                };
            }
        }
        heads.retain(|h| !op.covers(h));
        heads.push(op);
        heads.sort_by(|a, b| a.clock.cmp(&b.clock));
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
