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
