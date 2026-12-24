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
fn decode_job(frame: &[u8]) -> Result<(Id, &[u8])> {
    let (id, rest) = frame.split_at_checked(32).ok_or(Error::Invalid)?;
    Ok((id.try_into().map_err(|_| Error::Invalid)?, rest))
}
fn message(job_id: Id, digest: Id, output: Id) -> Vec<u8> {
    [b"lattice.receipt.v2".as_slice(), &job_id, &digest, &output].concat()
}
pub struct Job {
    pub job_id: Id,
    pub payload: Payload,
    pub privacy_allowed: bool,
    pub remote_p95: u64,
    pub margin: u64,
    pub local_p95: u64,
}
impl Job {
    pub fn fresh_id() -> Result<Id> {
        use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
        let mut id = [0; 32];
        OsRng.try_fill_bytes(&mut id).map_err(|_| Error::Invalid)?;
        Ok(id)
    }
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
        let (output, sig) = host.run(peer, self.job_id, task_digest)?;
        verify(peer, &message(self.job_id, task_digest, output), &sig)?;
        Ok(output)
    }
}
pub trait Fabric {
    fn run(&self, peer: Id, job_id: Id, task_digest: Id) -> Result<(Id, Signature)>;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut j = Job {
            job_id: Job::fresh_id().unwrap(),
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
        fn run(&self, _: Id, job_id: Id, digest: Id) -> Result<(Id, Signature)> {
            self.1.set(self.1.get() + 1);
            let output = Id::from(Sha256::digest(digest));
            Ok((output, self.0.sign(&message(job_id, digest, output))?))
        }
    }
    let worker = Worker(SigningKey::from_bytes(&[4; 32]), std::cell::Cell::new(0));
    let id = worker.0.public();
    let mut peers = Peers::default();
    peers.trusted.insert(id);
    let mut timing = Latencies::default();
    timing.record(10);
    let job = |payload| Job {
        job_id: Job::fresh_id().unwrap(),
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

pub struct SessionFabric<'a> {
    pub session: &'a crate::transport::Session,
    pub peers: &'a Peers,
    pub timeout: std::time::Duration,
    pub receipts: Option<&'a std::path::Path>,
}
impl SessionFabric<'_> {
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    pub async fn reassign(
        workers: &[SessionFabric<'_>],
        job: &Job,
        input: &[u8],
        mut cancel: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<Vec<u8>> {
        if !job.eligible() {
            return Err(Error::Denied);
        }
        for worker in workers {
            if worker.receipts.is_none() || input.len() > Self::MAX_BYTES {
                return Err(Error::Invalid);
            }
            worker.peers.authorize(worker.session.peer)?;
            tokio::select! {
                biased;
                _=&mut cancel=>return Err(Error::Denied),
                result=tokio::time::timeout(worker.timeout,worker.exchange_bytes(job.job_id,input))=>match result {
                    Ok(Ok(output))=>return Ok(output),
                    Ok(Err(Error::Replay))=>return Err(Error::Replay),
                    Ok(Err(_))|Err(_)=>continue,
                }
            }
        }
        Err(Error::Denied)
    }

    async fn exchange_bytes(&self, job_id: Id, input: &[u8]) -> Result<Vec<u8>> {
        let digest: Id = Sha256::digest(input).into();
        let (mut tx, mut rx) = self
            .session
            .connection
            .open_bi()
            .await
            .map_err(|_| Error::Denied)?;
        tx.write_all(&job_id).await.map_err(|_| Error::Denied)?;
        tx.write_all(&digest).await.map_err(|_| Error::Denied)?;
        tx.write_all(input).await.map_err(|_| Error::Denied)?;
        tx.finish().map_err(|_| Error::Denied)?;
        let reply = rx
            .read_to_end(Self::MAX_BYTES + 64)
            .await
            .map_err(|_| Error::Invalid)?;
        let (sig, bytes) = reply.split_at_checked(64).ok_or(Error::Invalid)?;
        self.record(job_id, digest, Sha256::digest(bytes).into(), sig)?;
        Ok(bytes.to_vec())
    }
    pub async fn serve_bytes(
        &self,
        key: &impl HardwareKey,
        worker: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
    ) -> Result<()> {
        self.peers.authorize(self.session.peer)?;
        tokio::time::timeout(self.timeout, async {
            let (mut tx, mut rx) = self
                .session
                .connection
                .accept_bi()
                .await
                .map_err(|_| Error::Denied)?;
            let frame = rx
                .read_to_end(Self::MAX_BYTES + 64)
                .await
                .map_err(|_| Error::Invalid)?;
            let (job_id, frame) = decode_job(&frame)?;
            let (hash, input) = frame.split_at_checked(32).ok_or(Error::Invalid)?;
            let digest: Id = Sha256::digest(input).into();
            if hash != digest {
                return Err(Error::Invalid);
            }
            self.peers.authorize(self.session.peer)?;
            let bytes = worker(input)?;
            if bytes.len() > Self::MAX_BYTES {
                return Err(Error::Invalid);
            }
            let output: Id = Sha256::digest(&bytes).into();
            let proof = key.sign(&message(job_id, digest, output))?;
            self.peers.authorize(self.session.peer)?;
            tx.write_all(&proof.to_bytes())
                .await
                .map_err(|_| Error::Denied)?;
            tx.write_all(&bytes).await.map_err(|_| Error::Denied)?;
            tx.finish().map_err(|_| Error::Denied)
        })
        .await
        .map_err(|_| Error::Denied)?
    }
    async fn exchange(&self, job_id: Id, digest: Id) -> Result<(Id, Signature)> {
        self.peers.authorize(self.session.peer)?;
        let (mut tx, mut rx) = self
            .session
            .connection
            .open_bi()
            .await
            .map_err(|_| Error::Denied)?;
        tx.write_all(&job_id).await.map_err(|_| Error::Denied)?;
        tx.write_all(&digest).await.map_err(|_| Error::Denied)?;
        tx.finish().map_err(|_| Error::Denied)?;
        let reply = rx.read_to_end(96).await.map_err(|_| Error::Invalid)?;
        self.peers.authorize(self.session.peer)?;
        let (output, sig) = reply.split_at_checked(32).ok_or(Error::Invalid)?;
        let output: Id = output.try_into().map_err(|_| Error::Invalid)?;
        let signature = self.record(job_id, digest, output, sig)?;
        Ok((output, signature))
    }
    fn record(&self, job_id: Id, digest: Id, output: Id, sig: &[u8]) -> Result<Signature> {
        self.peers.authorize(self.session.peer)?;
        let signature = Signature::from_slice(sig).map_err(|_| Error::Invalid)?;
        let peer = self.session.peer;
        verify(peer, &message(job_id, digest, output), &signature)?;
        if let Some(path) = self.receipts {
            disk::update(path, |rows: &mut Vec<Receipt>| {
                if rows.iter().any(|r| r.job_id == Some(job_id)) {
                    return Err(Error::Replay);
                }
                rows.push(Receipt {
                    job_id: Some(job_id),
                    peer,
                    digest,
                    output,
                    signature: sig.to_vec(),
                });
                Ok(())
            })?
        }
        Ok(signature)
    }
    pub async fn execute(
        &self,
        job: &Job,
        digest: Id,
        cancel: tokio::sync::oneshot::Receiver<()>,
        local: impl FnOnce() -> Result<Id>,
    ) -> Result<Id> {
        if !job.eligible() {
            return local();
        }
        let peer = self.session.peer;
        self.peers.authorize(peer)?;
        tokio::select! {
            biased;
            _ = cancel => Err(Error::Denied),
            response = tokio::time::timeout(self.timeout,self.exchange(job.job_id,digest)) => match response {
                Err(_) => local(),
                Ok(result) => result.map(|(output,_)|output),
            }
        }
    }
    pub async fn serve_one(
        &self,
        key: &impl HardwareKey,
        worker: impl FnOnce(Id) -> Result<Id>,
    ) -> Result<()> {
        self.peers.authorize(self.session.peer)?;
        let (mut tx, mut rx) =
            tokio::time::timeout(self.timeout, self.session.connection.accept_bi())
                .await
                .map_err(|_| Error::Denied)?
                .map_err(|_| Error::Denied)?;
        let frame = tokio::time::timeout(self.timeout, rx.read_to_end(64))
            .await
            .map_err(|_| Error::Denied)?
            .map_err(|_| Error::Invalid)?;
        let (job_id, bytes) = decode_job(&frame)?;
        let digest: Id = bytes.try_into().map_err(|_| Error::Invalid)?;
        self.peers.authorize(self.session.peer)?;
        let output = worker(digest)?;
        let proof = key.sign(&message(job_id, digest, output))?;
        self.peers.authorize(self.session.peer)?;
        tx.write_all(&[output.as_slice(), &proof.to_bytes()].concat())
            .await
            .map_err(|_| Error::Denied)?;
        tx.finish().map_err(|_| Error::Denied)
    }
}
impl Fabric for SessionFabric<'_> {
    fn run(&self, peer: Id, job_id: Id, digest: Id) -> Result<(Id, Signature)> {
        if peer != self.session.peer || tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::Denied);
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|_| Error::Denied)?;
        rt.block_on(async {
            tokio::time::timeout(self.timeout, self.exchange(job_id, digest))
                .await
                .map_err(|_| Error::Denied)?
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Receipt {
    pub job_id: Option<Id>,
    pub peer: Id,
    pub digest: Id,
    pub output: Id,
    signature: Vec<u8>,
}
impl Receipt {
    pub fn load(path: &std::path::Path, peers: &Peers) -> Result<Vec<Self>> {
        let rows: Vec<Self> = disk::load(path)?;
        let mut seen = BTreeSet::new();
        for row in &rows {
            if !seen.insert((row.job_id.is_some(), row.job_id.unwrap_or(row.digest))) {
                return Err(Error::Replay);
            }
            peers.authorize(row.peer)?;
            verify(
                row.peer,
                &row.job_id.map_or_else(
                    || [b"lattice.receipt.v1".as_slice(), &row.digest, &row.output].concat(),
                    |id| message(id, row.digest, row.output),
                ),
                &Signature::from_slice(&row.signature).map_err(|_| Error::Invalid)?,
            )?
        }
        Ok(rows)
    }
}
