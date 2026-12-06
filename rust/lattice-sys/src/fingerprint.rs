use sha2::{Digest, Sha256};

use crate::facts::{GpuDevice, OsInfo};

pub fn fingerprint(
    os: &OsInfo,
    chip: &str,
    total_memory: u64,
    gpus: &[GpuDevice],
    storage_id: &str,
) -> String {
    let mut hasher = Sha256::new();
    for part in [
        os.family.as_str(),
        os.major_version(),
        os.arch.as_str(),
        chip.trim(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    hasher.update(total_memory.to_le_bytes());
    for gpu in gpus {
        hasher.update(gpu.name.as_bytes());
        hasher.update([u8::from(gpu.unified)]);
        hasher.update(gpu.dedicated_bytes.unwrap_or(0).to_le_bytes());
    }
    hasher.update([0u8]);
    hasher.update(storage_id.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(7 + digest.len() * 2);
    out.push_str("sha256:");
    for byte in digest.iter() {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

const HEX: &[u8; 16] = b"0123456789abcdef";
