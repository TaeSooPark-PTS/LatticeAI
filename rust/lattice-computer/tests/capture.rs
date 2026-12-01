use std::sync::Arc;

use lattice_computer::capture::RegionCapturer;
use lattice_computer::stub::{ScriptedDesktop, SyntheticScreen};
use lattice_harness_api::computer::{
    CaptureRequest, DisplayInfo, LogicalRect, ScreenCapturer, UiElement, UiSnapshot,
};
use lattice_harness_api::ids::HandleId;
use lattice_harness_api::HarnessError;

const GREY: [u8; 4] = [90, 90, 90, 255];

fn display() -> DisplayInfo {
    DisplayInfo {
        display_id: 7,
        scale_factor: 2.0,
        logical: LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 400.0,
        },
        pixel_width: 1280,
        pixel_height: 800,
    }
}

fn secret_frame() -> LogicalRect {
    LogicalRect {
        x: 100.0,
        y: 100.0,
        width: 120.0,
        height: 20.0,
    }
}

fn inspector() -> Arc<ScriptedDesktop> {
    Arc::new(ScriptedDesktop::new(UiSnapshot {
        app_bundle_id: "com.example.app".to_string(),
        app_name: "Example".to_string(),
        window_title: "Login".to_string(),
        elements: vec![UiElement {
            id: "0.1".to_string(),
            role: "AXTextField".to_string(),
            label: "Password".to_string(),
            value: None,
            frame: secret_frame(),
            enabled: true,
            focused: true,
            secure: true,
            actions: Vec::new(),
            children: Vec::new(),
        }],
        display: display(),
        captured_ms: 0,
        truncated: false,
    }))
}

fn request(region: Option<LogicalRect>, previous: Option<HandleId>) -> CaptureRequest {
    CaptureRequest {
        region,
        app_bundle_id: None,
        max_edge_px: 300,
        previous,
        redact_secure: false,
    }
}

fn region() -> LogicalRect {
    LogicalRect {
        x: 0.0,
        y: 0.0,
        width: 320.0,
        height: 200.0,
    }
}

#[tokio::test]
async fn captures_are_downsized_stored_under_captures_and_diffed() {
    let data = tempfile::tempdir().expect("tempdir");
    let screen = Arc::new(SyntheticScreen::new(display(), GREY));
    let capturer = RegionCapturer::new(screen.clone(), data.path());
    let first = capturer
        .capture(request(Some(region()), None))
        .await
        .expect("first");
    assert!(!first.unchanged);
    assert_eq!((first.pixel_width, first.pixel_height), (300, 188));
    assert_eq!(first.estimated_vision_tokens, (300 * 188u32).div_ceil(750));
    let handle = first.handle.expect("handle");
    let captures = data.path().join("captures");
    assert!(std::path::Path::new(&handle.path).starts_with(&captures));
    let bytes = std::fs::read(&handle.path).expect("stored png");
    assert_eq!(bytes.len() as u64, handle.bytes);
    assert_eq!(handle.media_type, "image/png");

    let same = capturer
        .capture(request(Some(region()), Some(handle.id.clone())))
        .await
        .expect("same");
    assert!(same.unchanged);
    assert!(same.handle.is_none());
    assert_eq!(same.estimated_vision_tokens, 0);
    assert_eq!(std::fs::read_dir(&captures).expect("dir").count(), 1);

    screen.paint(
        LogicalRect {
            x: 200.0,
            y: 150.0,
            width: 40.0,
            height: 30.0,
        },
        [250, 10, 10, 255],
    );
    let moved = capturer
        .capture(request(Some(region()), Some(handle.id.clone())))
        .await
        .expect("moved");
    assert!(!moved.unchanged);
    assert!(moved.handle.is_some());
    assert!(!moved.changed_regions.is_empty());
    for changed in &moved.changed_regions {
        assert!(
            changed.x + changed.width > 190.0 && changed.x < 250.0,
            "{changed:?}"
        );
        assert!(
            changed.y + changed.height > 140.0 && changed.y < 190.0,
            "{changed:?}"
        );
    }

    let missing = capturer
        .capture(request(
            Some(region()),
            Some(HandleId::new("capture-unknown")),
        ))
        .await;
    assert!(matches!(missing, Err(HarnessError::NotFound { .. })));
}

#[tokio::test]
async fn secure_elements_are_blacked_out_before_storage() {
    let data = tempfile::tempdir().expect("tempdir");
    let screen = Arc::new(SyntheticScreen::new(display(), GREY));
    screen.paint(secret_frame(), [0, 200, 0, 255]);
    let capturer = RegionCapturer::new(screen.clone(), data.path()).with_inspector(inspector());
    let mut redacted = request(Some(region()), None);
    redacted.redact_secure = true;
    redacted.max_edge_px = 640;
    let redacted = capturer.capture(redacted).await.expect("redacted");

    screen.paint(secret_frame(), [0, 0, 0, 255]);
    let mut plain = request(Some(region()), None);
    plain.max_edge_px = 640;
    let blacked = capturer.capture(plain).await.expect("blacked");
    assert_eq!(
        redacted.handle.expect("handle").sha256,
        blacked.handle.expect("handle").sha256
    );

    let blind = RegionCapturer::new(screen, data.path());
    let mut fail_closed = request(Some(region()), None);
    fail_closed.redact_secure = true;
    assert!(matches!(
        blind.capture(fail_closed).await,
        Err(HarnessError::Unsupported { .. })
    ));
}

#[tokio::test]
async fn app_captures_use_the_window_region_and_never_the_whole_display() {
    let data = tempfile::tempdir().expect("tempdir");
    let window = LogicalRect {
        x: 300.0,
        y: 50.0,
        width: 200.0,
        height: 100.0,
    };
    let screen =
        Arc::new(SyntheticScreen::new(display(), GREY).with_window("com.example.app", window));
    let capturer = RegionCapturer::new(screen, data.path());
    let mut app = request(None, None);
    app.app_bundle_id = Some("com.example.app".to_string());
    let result = capturer.capture(app.clone()).await.expect("app capture");
    assert_eq!(result.region, window);
    app.app_bundle_id = Some("com.example.missing".to_string());
    assert!(capturer.capture(app).await.is_err());
    let whole = capturer.capture(request(None, None)).await.expect("whole");
    assert_eq!(whole.region, display().logical);
    assert_eq!(whole.pixel_width, 300);
}
