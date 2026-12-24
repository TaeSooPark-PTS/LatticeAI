#![no_main]

use std::io::Cursor;

use lattice_model_manifest::{gguf, KvDtype, SwaCells};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let fallback = u64::try_from(data.len()).unwrap_or(0);
    let Ok(manifest) = gguf::inspect_reader(Cursor::new(data), String::new(), fallback) else {
        return;
    };
    assert!(manifest.arch.layer_count() <= 1024);
    for (k, v) in [
        (KvDtype::F16, KvDtype::F16),
        (KvDtype::Q8_0, KvDtype::Q8_0),
        (KvDtype::Q4_0, KvDtype::Q4_0),
    ] {
        let short = manifest.arch.kv_bytes(4_096, k, v, SwaCells::Window { ubatch: 512 });
        let long = manifest.arch.kv_bytes(u32::MAX, k, v, SwaCells::Full);
        assert!(short <= long);
    }
    let _ = manifest.arch.recurrent_state_bytes();
    let _ = manifest.bytes.non_expert_bytes();
});
