#![no_main]

use lattice_model_manifest::safetensors;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok((bytes, _elements)) = safetensors::inspect_header_prefix(data) else {
        return;
    };
    assert!(bytes.vision_bytes <= bytes.total_weight_bytes);
    assert!(bytes.expert_bytes <= bytes.total_weight_bytes);
    let _ = bytes.non_expert_bytes();
});
