#![no_main]

use lattice_ingest_pipeline::parse::{native_parse_bytes_full, FULL_CONTENT_CHARS};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(Some(document)) = native_parse_bytes_full("input.hwpx", data) {
        if let Some(text) = document.get("content").and_then(|value| value.as_str()) {
            assert!(text.chars().count() <= FULL_CONTENT_CHARS);
        }
    }
});
