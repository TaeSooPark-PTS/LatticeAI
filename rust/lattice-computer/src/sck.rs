use std::ffi::{c_char, c_void, CStr};
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use lattice_harness_api::computer::{DisplayInfo, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};
use objc2::msg_send;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool};

use crate::capture::{FrameSource, GrabPlan};
use crate::desktop;
use crate::ffi;
use crate::permissions;
use crate::roi_diff::Frame;

const COMPLETION_TIMEOUT: Duration = Duration::from_secs(10);

struct Sendable<T>(T);

unsafe impl<T> Send for Sendable<T> {}

fn backend(detail: impl Into<String>, transient: bool) -> HarnessError {
    HarnessError::backend("screencapturekit", detail, transient)
}

fn class(name: &CStr) -> HarnessResult<&'static AnyClass> {
    AnyClass::get(name).ok_or_else(|| {
        HarnessError::unsupported(format!(
            "ScreenCaptureKit class {} on this macOS version",
            name.to_string_lossy()
        ))
    })
}

fn ns_string(object: *mut AnyObject) -> String {
    if object.is_null() {
        return String::new();
    }
    let utf8: *const c_char = unsafe { msg_send![object, UTF8String] };
    if utf8.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(utf8) }
        .to_string_lossy()
        .into_owned()
}

fn error_text(error: *mut AnyObject) -> String {
    if error.is_null() {
        return "no result and no error".to_string();
    }
    let description: *mut AnyObject = unsafe { msg_send![error, localizedDescription] };
    ns_string(description)
}

fn wait<T>(receiver: mpsc::Receiver<Result<Sendable<T>, String>>, what: &str) -> HarnessResult<T> {
    match receiver.recv_timeout(COMPLETION_TIMEOUT) {
        Ok(Ok(value)) => Ok(value.0),
        Ok(Err(detail)) => Err(backend(format!("{what}: {detail}"), false)),
        Err(_) => Err(HarnessError::Timeout {
            operation: what.to_string(),
            millis: COMPLETION_TIMEOUT.as_millis() as u64,
        }),
    }
}

fn shareable_content() -> HarnessResult<Retained<AnyObject>> {
    let content_class = class(c"SCShareableContent")?;
    let (sender, receiver) = mpsc::channel();
    let block = RcBlock::new(move |content: *mut AnyObject, error: *mut AnyObject| {
        let result = match unsafe { Retained::retain(content) } {
            Some(content) => Ok(Sendable(content)),
            None => Err(error_text(error)),
        };
        let _ = sender.send(result);
    });
    unsafe {
        let _: () = msg_send![content_class, getShareableContentWithCompletionHandler: &*block];
    }
    wait(receiver, "SCShareableContent")
}

fn array_items(array: &AnyObject) -> Vec<*mut AnyObject> {
    let count: usize = unsafe { msg_send![array, count] };
    (0..count)
        .map(|index| unsafe { msg_send![array, objectAtIndex: index] })
        .collect()
}

fn find_display(content: &AnyObject, display_id: u32) -> HarnessResult<*mut AnyObject> {
    let displays: Retained<AnyObject> = unsafe { msg_send![content, displays] };
    array_items(&displays)
        .into_iter()
        .find(|display| {
            let id: u32 = unsafe { msg_send![*display, displayID] };
            id == display_id
        })
        .ok_or_else(|| HarnessError::not_found(format!("shareable display {display_id}")))
}

fn find_application(content: &AnyObject, bundle_id: &str) -> HarnessResult<*mut AnyObject> {
    let applications: Retained<AnyObject> = unsafe { msg_send![content, applications] };
    array_items(&applications)
        .into_iter()
        .find(|application| {
            let identifier: *mut AnyObject = unsafe { msg_send![*application, bundleIdentifier] };
            ns_string(identifier) == bundle_id
        })
        .ok_or_else(|| HarnessError::not_found(format!("shareable application {bundle_id}")))
}

fn content_filter(content: &AnyObject, plan: &GrabPlan) -> HarnessResult<Retained<AnyObject>> {
    let display = find_display(content, plan.display.display_id)?;
    let array_class = class(c"NSArray")?;
    let filter_class = class(c"SCContentFilter")?;
    let empty: Retained<AnyObject> = unsafe { msg_send![array_class, array] };
    let allocated: Allocated<AnyObject> = unsafe { msg_send![filter_class, alloc] };
    let filter: Option<Retained<AnyObject>> = match &plan.app_bundle_id {
        Some(bundle_id) => {
            let application = find_application(content, bundle_id)?;
            let applications: Retained<AnyObject> =
                unsafe { msg_send![array_class, arrayWithObject: application] };
            unsafe {
                msg_send![
                    allocated,
                    initWithDisplay: display,
                    includingApplications: &*applications,
                    exceptingWindows: &*empty
                ]
            }
        }
        None => unsafe {
            msg_send![allocated, initWithDisplay: display, excludingWindows: &*empty]
        },
    };
    filter.ok_or_else(|| backend("SCContentFilter init returned nil", false))
}

pub fn source_rect(display: &DisplayInfo, region: LogicalRect) -> ffi::CgRect {
    ffi::CgRect {
        origin: ffi::CgPoint {
            x: region.x - display.logical.x,
            y: region.y - display.logical.y,
        },
        size: ffi::CgSize {
            width: region.width,
            height: region.height,
        },
    }
}

fn configuration(plan: &GrabPlan) -> HarnessResult<Retained<AnyObject>> {
    let config_class = class(c"SCStreamConfiguration")?;
    let config: Retained<AnyObject> = unsafe { msg_send![config_class, new] };
    let rect = source_rect(&plan.display, plan.region);
    unsafe {
        let _: () = msg_send![&*config, setSourceRect: rect];
        let _: () = msg_send![&*config, setWidth: plan.width as usize];
        let _: () = msg_send![&*config, setHeight: plan.height as usize];
        let _: () = msg_send![&*config, setShowsCursor: Bool::NO];
    }
    Ok(config)
}

fn screenshot(filter: &AnyObject, config: &AnyObject) -> HarnessResult<ffi::CgImageRef> {
    let manager = class(c"SCScreenshotManager")?;
    let (sender, receiver) = mpsc::channel();
    let block = RcBlock::new(move |image: *mut c_void, error: *mut AnyObject| {
        let result = if image.is_null() {
            Err(error_text(error))
        } else {
            Ok(Sendable(unsafe { ffi::CGImageRetain(image) }))
        };
        let _ = sender.send(result);
    });
    unsafe {
        let _: () = msg_send![
            manager,
            captureImageWithFilter: filter,
            configuration: config,
            completionHandler: &*block
        ];
    }
    wait(receiver, "SCScreenshotManager")
}

fn rasterize(image: ffi::CgImageRef, width: u32, height: u32) -> HarnessResult<Frame> {
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let context = unsafe {
        let space = ffi::CGColorSpaceCreateDeviceRGB();
        let context = ffi::CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width as usize,
            height as usize,
            8,
            width as usize * 4,
            space,
            ffi::ALPHA_PREMULTIPLIED_LAST | ffi::BYTE_ORDER_32_BIG,
        );
        ffi::CGColorSpaceRelease(space);
        context
    };
    if context.is_null() {
        unsafe { ffi::CGImageRelease(image) };
        return Err(HarnessError::internal(
            "CGBitmapContextCreate returned null",
        ));
    }
    let target = ffi::CgRect {
        origin: ffi::CgPoint::default(),
        size: ffi::CgSize {
            width: f64::from(width),
            height: f64::from(height),
        },
    };
    unsafe {
        ffi::CGContextDrawImage(context, target, image);
        ffi::CGContextRelease(context);
        ffi::CGImageRelease(image);
    }
    Frame::new(width, height, rgba)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScreenCaptureKitSource;

impl FrameSource for ScreenCaptureKitSource {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        desktop::displays()
    }

    fn app_region(&self, bundle_id: &str) -> HarnessResult<LogicalRect> {
        desktop::app_window_region(bundle_id)
    }

    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        permissions::require_screen_recording()?;
        autoreleasepool(|_| {
            let content = shareable_content()?;
            let filter = content_filter(&content, plan)?;
            let config = configuration(plan)?;
            let image = screenshot(&filter, &config)?;
            rasterize(image, plan.width, plan.height)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::RegionCapturer;
    use lattice_harness_api::computer::{CaptureRequest, ScreenCapturer};
    use std::sync::Arc;

    #[test]
    fn the_source_rect_is_display_local_in_points() {
        let display = DisplayInfo {
            display_id: 2,
            scale_factor: 2.0,
            logical: LogicalRect {
                x: 1512.0,
                y: -200.0,
                width: 1920.0,
                height: 1080.0,
            },
            pixel_width: 3840,
            pixel_height: 2160,
        };
        let rect = source_rect(
            &display,
            LogicalRect {
                x: 1600.0,
                y: 0.0,
                width: 300.0,
                height: 200.0,
            },
        );
        assert_eq!(rect.origin, ffi::CgPoint { x: 88.0, y: 200.0 });
        assert_eq!(
            rect.size,
            ffi::CgSize {
                width: 300.0,
                height: 200.0
            }
        );
    }

    #[test]
    fn the_capture_classes_exist_on_this_macos() {
        for name in [
            c"SCShareableContent",
            c"SCContentFilter",
            c"SCStreamConfiguration",
            c"SCScreenshotManager",
        ] {
            assert!(class(name).is_ok(), "{name:?}");
        }
    }

    #[tokio::test]
    #[ignore = "captures the live screen; needs the Screen Recording TCC grant"]
    async fn live_region_capture_is_stored_under_captures() {
        let dir = tempfile::tempdir().expect("tempdir");
        let capturer = RegionCapturer::new(Arc::new(ScreenCaptureKitSource), dir.path());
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
        assert!(handle
            .path
            .starts_with(&*dir.path().join("captures").to_string_lossy()));
        assert!(result.pixel_width <= 256);
    }
}
