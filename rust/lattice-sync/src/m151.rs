use crate::*;
pub enum Payload {
    Model,
    Embedding,
    Render,
    LocalOnly,
    InputGuard,
    Permit,
    Screen,
}
pub struct Job {
    pub payload: Payload,
    pub privacy_allowed: bool,
    pub remote_p95: u64,
    pub margin: u64,
    pub local_p95: u64,
}
impl Job {
    pub fn eligible(&self) -> bool {
        self.privacy_allowed
            && matches!(
                self.payload,
                Payload::Model | Payload::Embedding | Payload::Render
            )
            && self
                .remote_p95
                .checked_add(self.margin)
                .is_some_and(|v| v < self.local_p95)
    }
    pub fn delegate(
        &self,
        peers: &Peers,
        peer: Id,
        task_digest: Id,
        host: &impl Fabric,
    ) -> Result<Id> {
        peers.authorize(peer)?;
        if !self.eligible() {
            return Err(Error::Denied);
        }
        let (output, sig) = host.run(peer, task_digest)?;
        verify(
            peer,
            &[b"lattice.receipt.v1".as_slice(), &task_digest, &output].concat(),
            &sig,
        )?;
        Ok(output)
    }
}
pub trait Fabric {
    fn run(&self, peer: Id, task_digest: Id) -> Result<(Id, Signature)>;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut j = Job {
            payload: Payload::Screen,
            privacy_allowed: true,
            remote_p95: 1,
            margin: 1,
            local_p95: 3,
        };
        assert!(!j.eligible());
        j.payload = Payload::Model;
        assert!(j.eligible());
        j.local_p95 = 2;
        assert!(!j.eligible());
    }
}

#[derive(Default)]
pub struct Latencies(std::collections::VecDeque<u64>);
impl Latencies {
    pub fn record(&mut self, micros: u64) {
        if self.0.len() == 100 {
            self.0.pop_front();
        }
        self.0.push_back(micros)
    }
    pub fn p95(&self) -> Option<u64> {
        let mut samples: Vec<_> = self.0.iter().copied().collect();
        samples.sort_unstable();
        samples
            .get((samples.len() * 95).div_ceil(100).checked_sub(1)?)
            .copied()
    }
    pub fn batch(
        &mut self,
        jobs: &[(Job, Id)],
        peers: &Peers,
        peer: Id,
        host: &impl Fabric,
    ) -> Result<Vec<Id>> {
        jobs.iter()
            .map(|(job, digest)| {
                let measured = self.p95().ok_or(Error::Denied)?;
                if measured
                    .checked_add(job.margin)
                    .is_none_or(|t| t >= job.local_p95)
                {
                    return Err(Error::Denied);
                }
                let start = std::time::Instant::now();
                let output = job.delegate(peers, peer, *digest, host)?;
                self.record(
                    start
                        .elapsed()
                        .as_micros()
                        .try_into()
                        .map_err(|_| Error::Invalid)?,
                );
                Ok(output)
            })
            .collect()
    }
}
#[test]
fn percentile() {
    let mut l = Latencies::default();
    assert_eq!(l.p95(), None);
    for t in 1..=101 {
        l.record(t)
    }
    assert_eq!(l.p95(), Some(96));
}

#[test]
fn signed_batch() {
    use ed25519_dalek::SigningKey;
    struct Worker(SigningKey, std::cell::Cell<usize>);
    impl Fabric for Worker {
        fn run(&self, _: Id, digest: Id) -> Result<(Id, Signature)> {
            self.1.set(self.1.get() + 1);
            let output = Id::from(Sha256::digest(digest));
            Ok((
                output,
                self.0
                    .sign(&[b"lattice.receipt.v1".as_slice(), &digest, &output].concat())?,
            ))
        }
    }
    let worker = Worker(SigningKey::from_bytes(&[4; 32]), std::cell::Cell::new(0));
    let id = worker.0.public();
    let mut peers = Peers::default();
    peers.trusted.insert(id);
    let mut timing = Latencies::default();
    timing.record(10);
    let job = |payload| Job {
        payload,
        privacy_allowed: true,
        remote_p95: 10,
        margin: 5,
        local_p95: 10_000_000,
    };
    let jobs = [
        (job(Payload::Embedding), [1; 32]),
        (job(Payload::Render), [2; 32]),
    ];
    assert_eq!(timing.batch(&jobs, &peers, id, &worker).unwrap().len(), 2);
    for blocked in [
        Payload::Screen,
        Payload::Permit,
        Payload::LocalOnly,
        Payload::InputGuard,
    ] {
        assert_eq!(
            timing.batch(&[(job(blocked), [1; 32])], &peers, id, &worker),
            Err(Error::Denied)
        );
    }
    peers.revoke(id);
    assert_eq!(timing.batch(&jobs, &peers, id, &worker), Err(Error::Denied));
    assert_eq!(worker.1.get(), 2);
}
