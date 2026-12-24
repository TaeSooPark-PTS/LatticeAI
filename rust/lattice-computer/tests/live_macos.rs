#![cfg(target_os = "macos")]

use std::sync::Arc;

use lattice_computer::RegionCapturer;
use lattice_harness_api::computer::{CaptureRequest, LogicalRect, ScreenCapturer};

#[tokio::test]
#[ignore = "captures the live screen; needs the Screen Recording TCC grant"]
async fn live_region_capture_is_memory_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let capturer = RegionCapturer::new(
        Arc::new(lattice_desktop_macos::sck::ScreenCaptureKitSource),
        dir.path(),
    )
    .with_inspector(Arc::new(lattice_desktop_macos::ax::AxInspector::new()));
    let result = capturer
        .capture(CaptureRequest {
            region: Some(LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 120.0,
            }),
            app_bundle_id: None,
            max_edge_px: 256,
            previous: None,
            redact_secure: false,
        })
        .await
        .expect("capture");
    let handle = result.handle.expect("handle");
    assert!(handle.path.starts_with("memory://"));
    assert!(result.pixel_width <= 256);
}
