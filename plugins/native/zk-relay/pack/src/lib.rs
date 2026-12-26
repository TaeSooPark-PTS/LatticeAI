use lattice_pack_sdk::{Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct ZkRelay;

use serde_json::json;
use zk_relay as lib;
impl Pack for ZkRelay {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "pad" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid zk-relay input");
        let ciphertext = lattice_pack_sdk::read_all(
            host,
            request.blob("ciphertext").ok_or_else(invalid)?,
            16000000,
        )?;
        let frame = lib::padded(&ciphertext).ok_or_else(invalid)?;
        Ok(Outcome::of(&json!({"result":frame.len()}))?.with_file(
            "frame.bin",
            "application/octet-stream",
            frame.to_vec(),
        ))
    }
}
