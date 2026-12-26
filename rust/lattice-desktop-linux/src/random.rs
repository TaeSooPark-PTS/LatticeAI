//! Random numbers from the kernel.

use std::fs::File;
use std::io::Read;

use lattice_harness_api::{HarnessError, HarnessResult};

/// A random number that is never zero.
pub(crate) fn nonce() -> HarnessResult<i64> {
    let mut bytes = [0u8; 8];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|error| HarnessError::internal(format!("random marker: {error}")))?;
    Ok(i64::from_ne_bytes(bytes) | 1)
}
