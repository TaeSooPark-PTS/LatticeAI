#![no_main]

use lattice_model_manifest::{safetensors, KvDtype, SwaCells};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(arch) = safetensors::inspect_config(data) else {
        return;
    };
    assert!(arch.layer_count() <= 1024);
    let _ = arch.kv_bytes(u32::MAX, KvDtype::F16, KvDtype::F16, SwaCells::Full);
    let _ = arch.recurrent_state_bytes();
});
