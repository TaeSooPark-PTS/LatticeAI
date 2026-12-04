use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const STATE_MAGIC: &[u8; 8] = b"LATSEQV1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceSlot {
    pub seq_id: u64,
    pub tokens: Vec<u32>,
    pub shared_prefix_len: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedState {
    tokens: Vec<u32>,
    shared_prefix_len: usize,
}

pub struct SequenceManager {
    next_id: u64,
    bytes_per_token: u64,
    sequences: BTreeMap<u64, SequenceSlot>,
}

impl SequenceManager {
    pub fn new(bytes_per_token: u64) -> Self {
        Self {
            next_id: 1,
            bytes_per_token: bytes_per_token.max(1),
            sequences: BTreeMap::new(),
        }
    }

    pub fn create(&mut self, tokens: Vec<u32>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.sequences.insert(
            id,
            SequenceSlot {
                seq_id: id,
                tokens,
                shared_prefix_len: 0,
            },
        );
        id
    }

    pub fn fork(&mut self, source_seq: u64) -> HarnessResult<u64> {
        let src = self
            .sequences
            .get(&source_seq)
            .ok_or_else(|| HarnessError::not_found(format!("sequence {source_seq} not found")))?
            .clone();
        let id = self.next_id;
        self.next_id += 1;
        let shared = src.tokens.len();
        self.sequences.insert(
            id,
            SequenceSlot {
                seq_id: id,
                tokens: src.tokens,
                shared_prefix_len: shared,
            },
        );
        Ok(id)
    }

    pub fn append(&mut self, seq_id: u64, tokens: &[u32]) -> HarnessResult<usize> {
        let slot = self
            .sequences
            .get_mut(&seq_id)
            .ok_or_else(|| HarnessError::not_found(format!("sequence {seq_id} not found")))?;
        slot.tokens.extend_from_slice(tokens);
        Ok(slot.tokens.len())
    }

    pub fn rewind(&mut self, seq_id: u64, new_len: usize) -> HarnessResult<usize> {
        let slot = self
            .sequences
            .get_mut(&seq_id)
            .ok_or_else(|| HarnessError::not_found(format!("sequence {seq_id} not found")))?;
        if new_len > slot.tokens.len() {
            return Err(HarnessError::invalid(format!(
                "rewind target {new_len} exceeds sequence length {}",
                slot.tokens.len()
            )));
        }
        slot.tokens.truncate(new_len);
        slot.shared_prefix_len = slot.shared_prefix_len.min(new_len);
        Ok(slot.tokens.len())
    }

    pub fn tokens(&self, seq_id: u64) -> HarnessResult<&[u32]> {
        let slot = self
            .sequences
            .get(&seq_id)
            .ok_or_else(|| HarnessError::not_found(format!("sequence {seq_id} not found")))?;
        Ok(&slot.tokens)
    }

    pub fn delete(&mut self, seq_id: u64) -> HarnessResult<()> {
        self.sequences
            .remove(&seq_id)
            .map(|_| ())
            .ok_or_else(|| HarnessError::not_found(format!("sequence {seq_id} not found")))
    }

    pub fn save_state(&self, seq_id: u64, path: &Path) -> HarnessResult<(u64, String)> {
        let slot = self
            .sequences
            .get(&seq_id)
            .ok_or_else(|| HarnessError::not_found(format!("sequence {seq_id} not found")))?;
        let payload = serde_json::to_vec(&PersistedState {
            tokens: slot.tokens.clone(),
            shared_prefix_len: slot.shared_prefix_len,
        })
        .map_err(|err| HarnessError::internal(format!("serialize state: {err}")))?;
        let digest = Sha256::digest(&payload);
        let hex = hex_digest(&digest);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| HarnessError::internal(format!("create state dir: {err}")))?;
            }
        }
        let mut raw = Vec::with_capacity(STATE_MAGIC.len() + 32 + payload.len());
        raw.extend_from_slice(STATE_MAGIC);
        raw.extend_from_slice(&digest);
        raw.extend_from_slice(&payload);
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, &raw)
            .map_err(|err| HarnessError::internal(format!("write temp state: {err}")))?;
        fs::rename(&tmp, path)
            .map_err(|err| HarnessError::internal(format!("rename state file: {err}")))?;
        Ok((raw.len() as u64, hex))
    }

    pub fn restore_state(&mut self, path: &Path) -> HarnessResult<(u64, usize)> {
        let raw = fs::read(path).map_err(|err| {
            HarnessError::internal(format!("read state {}: {err}", path.display()))
        })?;
        let header_len = STATE_MAGIC.len() + 32;
        if raw.len() < header_len || &raw[..STATE_MAGIC.len()] != STATE_MAGIC {
            return Err(HarnessError::invalid("corrupt sequence state header"));
        }
        let expected = &raw[STATE_MAGIC.len()..header_len];
        let payload = &raw[header_len..];
        let actual = Sha256::digest(payload);
        if actual.as_slice() != expected {
            return Err(HarnessError::invalid("sequence state checksum mismatch"));
        }
        let state: PersistedState = serde_json::from_slice(payload)
            .map_err(|err| HarnessError::invalid(format!("invalid state body: {err}")))?;
        let len = state.tokens.len();
        let id = self.create(state.tokens);
        if let Some(slot) = self.sequences.get_mut(&id) {
            slot.shared_prefix_len = state.shared_prefix_len;
        }
        Ok((id, len))
    }

    pub fn active_count(&self) -> usize {
        self.sequences.len()
    }

    pub fn total_tokens(&self) -> usize {
        self.sequences
            .values()
            .map(|s| s.tokens.len().saturating_sub(s.shared_prefix_len))
            .sum::<usize>()
            .max(
                self.sequences
                    .values()
                    .map(|s| s.tokens.len())
                    .max()
                    .unwrap_or(0),
            )
    }

    pub fn kv_bytes_used(&self) -> u64 {
        (self.total_tokens() as u64).saturating_mul(self.bytes_per_token)
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_fork_rewind_save_restore_and_reject_tampering() {
        let mut mgr = SequenceManager::new(1024);
        let root = mgr.create(vec![10, 20, 30, 40]);
        let child = mgr.fork(root).expect("fork");
        assert_eq!(mgr.append(child, &[50, 60]).expect("append"), 6);
        assert_eq!(mgr.rewind(child, 5).expect("rewind"), 5);
        assert_eq!(mgr.tokens(child).expect("tokens"), &[10, 20, 30, 40, 50]);

        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("slot.state");
        let (bytes, sha) = mgr.save_state(child, &file).expect("save");
        assert!(bytes > 40 && sha.len() == 64);

        let (restored, len) = mgr.restore_state(&file).expect("restore");
        assert_eq!(len, 5);
        assert_eq!(
            mgr.tokens(restored).expect("restored"),
            &[10, 20, 30, 40, 50]
        );

        let mut corrupted = fs::read(&file).expect("read");
        if let Some(last) = corrupted.last_mut() {
            *last ^= 0xFF;
        }
        fs::write(&file, corrupted).expect("tamper");
        assert!(mgr.restore_state(&file).is_err());
    }
}
