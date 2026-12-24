//! Reading the text of a captured frame with the Vision framework.

use std::ffi::c_void;
use std::ptr;

use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::TextReader;
use lattice_control_core::screen::{TextRegion, TextSource};
use lattice_harness_api::computer::LogicalRect;
use lattice_harness_api::{HarnessError, HarnessResult};
use objc2::msg_send;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyObject, Bool};

use crate::ffi;
use crate::sck::{array_items, class, error_text, ns_string};

const ACCURATE: isize = 0;
/// The language a mixed line is read in first.
const LANGUAGES: [&str; 2] = ["ko-KR", "en-US"];

struct Image(ffi::CgImageRef);

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the image is non-null, owned by this value and released once.
        unsafe { ffi::CGImageRelease(self.0) };
    }
}

fn image_of(frame: &Frame) -> HarnessResult<Image> {
    let mut rgba = frame.rgba.clone();
    // SAFETY: `rgba` owns width*height*4 bytes, matching the row stride and height passed, and outlives the context. The image made from it is a copy.
    let image = unsafe {
        let space = ffi::CGColorSpaceCreateDeviceRGB();
        let context = ffi::CGBitmapContextCreate(
            rgba.as_mut_ptr().cast::<c_void>(),
            frame.width as usize,
            frame.height as usize,
            8,
            frame.width as usize * 4,
            space,
            ffi::ALPHA_PREMULTIPLIED_LAST | ffi::BYTE_ORDER_32_BIG,
        );
        ffi::CGColorSpaceRelease(space);
        if context.is_null() {
            return Err(HarnessError::internal(
                "CGBitmapContextCreate returned null",
            ));
        }
        let image = ffi::CGBitmapContextCreateImage(context);
        ffi::CGContextRelease(context);
        image
    };
    if image.is_null() {
        return Err(HarnessError::internal(
            "CGBitmapContextCreateImage returned null",
        ));
    }
    Ok(Image(image))
}

/// Turns a box in the unit square that counts from the bottom into points.
fn place(unit: ffi::CgRect, region: LogicalRect) -> LogicalRect {
    LogicalRect {
        x: region.x + unit.origin.x * region.width,
        y: region.y + (1.0 - unit.origin.y - unit.size.height) * region.height,
        width: unit.size.width * region.width,
        height: unit.size.height * region.height,
    }
}

fn recognize(frame: &Frame, region: LogicalRect, window: u64) -> HarnessResult<Vec<TextRegion>> {
    let failed = |detail: String| HarnessError::backend("vision", detail, true);
    let image = image_of(frame)?;
    let languages = CFArray::from_CFTypes(&LANGUAGES.map(CFString::from_static_string));
    let options =
        core_foundation::dictionary::CFDictionary::<CFString, CFString>::from_CFType_pairs(&[]);
    let (array_class, request_class, handler_class) = (
        class(c"NSArray")?,
        class(c"VNRecognizeTextRequest")?,
        class(c"VNImageRequestHandler")?,
    );
    // SAFETY: both classes answer these messages with the argument types given, the arrays, strings and dictionaries are toll-free bridged and outlive the calls, and every returned object is retained before use.
    let results: Option<Retained<AnyObject>> = unsafe {
        let request: Allocated<AnyObject> = msg_send![request_class, alloc];
        let request: Retained<AnyObject> = msg_send![request, init];
        let _: () = msg_send![&*request, setRecognitionLevel: ACCURATE];
        let _: () = msg_send![&*request, setUsesLanguageCorrection: false];
        let _: () = msg_send![&*request, setRecognitionLanguages: languages.as_concrete_TypeRef().cast::<AnyObject>()];
        let handler: Allocated<AnyObject> = msg_send![handler_class, alloc];
        let handler: Retained<AnyObject> = msg_send![
            handler,
            initWithCGImage: image.0,
            options: options.as_concrete_TypeRef().cast::<AnyObject>()
        ];
        let requests: Retained<AnyObject> = msg_send![array_class, arrayWithObject: &*request];
        let mut error: *mut AnyObject = ptr::null_mut();
        let done: Bool = msg_send![
            &*handler,
            performRequests: &*requests,
            error: &mut error
        ];
        if !done.as_bool() {
            return Err(failed(error_text(error)));
        }
        msg_send![&*request, results]
    };
    let results = results.ok_or_else(|| failed("no results".into()))?;
    let mut found = Vec::new();
    for observation in array_items(&results) {
        // SAFETY: each item is a VNRecognizedTextObservation borrowed from the retained array, and a candidate is retained by the array that holds it.
        let (unit, text) = unsafe {
            let unit: ffi::CgRect = msg_send![observation, boundingBox];
            let candidates: Retained<AnyObject> = msg_send![observation, topCandidates: 1usize];
            let best = array_items(&candidates).first().map(|best| {
                let string: *mut AnyObject = msg_send![*best, string];
                ns_string(string)
            });
            (unit, best.unwrap_or_default())
        };
        if !text.is_empty() {
            found.push(TextRegion {
                text,
                frame: place(unit, region),
                window,
                source: TextSource::Recognized,
                secure: false,
            });
        }
    }
    Ok(found)
}

/// Reads Korean and English text on this Mac. Nothing leaves the process.
#[derive(Debug, Clone, Copy, Default)]
pub struct VisionReader;

impl TextReader for VisionReader {
    fn read(
        &self,
        frame: &Frame,
        region: LogicalRect,
        window: u64,
    ) -> HarnessResult<Vec<TextRegion>> {
        autoreleasepool(|_| recognize(frame, region, window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_foundation::dictionary::CFDictionary;

    const REGION: LogicalRect = LogicalRect {
        x: 100.0,
        y: 50.0,
        width: 450.0,
        height: 100.0,
    };

    /// A white frame of 900 by 200 pixels with one line of black text.
    fn written(text: &str) -> Frame {
        let (width, height) = (900usize, 200usize);
        let mut rgba = vec![255u8; width * height * 4];
        let string = CFString::new(text);
        let key = CFString::from_static_string("NSFont");
        // SAFETY: `rgba` matches the size and stride of the context and outlives it, AppKit draws text into a graphics context on any thread, and every object is live for the calls that use it.
        unsafe {
            let space = ffi::CGColorSpaceCreateDeviceRGB();
            let context = ffi::CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                space,
                ffi::ALPHA_PREMULTIPLIED_LAST | ffi::BYTE_ORDER_32_BIG,
            );
            let graphics = class(c"NSGraphicsContext").expect("graphics");
            let own: Retained<AnyObject> = msg_send![
                graphics,
                graphicsContextWithCGContext: context,
                flipped: false
            ];
            let _: () = msg_send![graphics, setCurrentContext: &*own];
            let font: Retained<AnyObject> =
                msg_send![class(c"NSFont").expect("font"), systemFontOfSize: 44.0f64];
            let font = core_foundation::base::CFType::wrap_under_get_rule(
                Retained::as_ptr(&font).cast::<c_void>(),
            );
            let attributes = CFDictionary::from_CFType_pairs(&[(key, font)]);
            let _: () = msg_send![
                string.as_concrete_TypeRef().cast::<AnyObject>(),
                drawAtPoint: ffi::CgPoint { x: 40.0, y: 70.0 },
                withAttributes: attributes.as_concrete_TypeRef().cast::<AnyObject>()
            ];
            let _: () = msg_send![graphics, setCurrentContext: ptr::null::<AnyObject>()];
            ffi::CGContextRelease(context);
            ffi::CGColorSpaceRelease(space);
        }
        Frame::new(width as u32, height as u32, rgba).expect("frame")
    }

    #[test]
    fn korean_and_english_text_is_read_with_its_place() {
        let found = VisionReader
            .read(&written("비밀번호 확인 hunter2"), REGION, 9)
            .expect("read");
        let text: Vec<&str> = found.iter().map(|region| region.text.as_str()).collect();
        assert!(text.concat().contains("비밀번호"), "{text:?}");
        assert!(text.concat().contains("hunter2"), "{text:?}");
        let frame = found[0].frame;
        assert!((frame.x - 120.0).abs() < 8.0, "{frame:?}");
        assert!(
            frame.y > 60.0 && frame.y + frame.height < 130.0,
            "{frame:?}"
        );
        assert_eq!(found[0].window, 9);
    }

    #[test]
    fn an_empty_picture_has_no_text() {
        let found = VisionReader.read(&written(""), REGION, 1).expect("read");
        assert!(found.is_empty(), "{found:?}");
    }
}
