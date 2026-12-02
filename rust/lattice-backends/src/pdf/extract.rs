use lattice_harness_api::perception::{BoundingBox, LayoutChar, PageImage, RuledLine};
use pdfium_render::prelude::*;

pub struct RawPage {
    pub width: f32,
    pub height: f32,
    pub chars: Vec<LayoutChar>,
    pub rules: Vec<RuledLine>,
    pub images: Vec<PageImage>,
}

const AXIS_EPSILON: f32 = 0.01;

fn flip(page_height: f32, left: f32, top: f32, right: f32, bottom: f32) -> BoundingBox {
    BoundingBox {
        x0: left.min(right),
        top: page_height - top.max(bottom),
        x1: left.max(right),
        bottom: page_height - top.min(bottom),
    }
}

fn collect_chars(page: &PdfPage<'_>, height: f32) -> Vec<LayoutChar> {
    let Ok(text) = page.text() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in text.chars().iter() {
        if c.is_generated().unwrap_or(false) {
            continue;
        }
        let Some(value) = c.unicode_string() else {
            continue;
        };
        if value.is_empty() || value.chars().all(|ch| ch == '\r' || ch == '\n') {
            continue;
        }
        let Ok(rect) = c.loose_bounds() else {
            continue;
        };
        out.push(LayoutChar {
            text: value,
            bbox: flip(
                height,
                rect.left().value,
                rect.top().value,
                rect.right().value,
                rect.bottom().value,
            ),
            font_size: c.scaled_font_size().value,
        });
    }
    out
}

fn push_segment(rules: &mut Vec<RuledLine>, height: f32, from: (f32, f32), to: (f32, f32)) {
    let horizontal = (from.1 - to.1).abs() <= AXIS_EPSILON;
    let vertical = (from.0 - to.0).abs() <= AXIS_EPSILON;
    if !(horizontal || vertical) || (horizontal && vertical) {
        return;
    }
    rules.push(RuledLine {
        bbox: flip(height, from.0, from.1, to.0, to.1),
        horizontal,
    });
}

fn collect_path(path: &PdfPagePathObject<'_>, height: f32, rules: &mut Vec<RuledLine>) {
    let segments = match path.matrix() {
        Ok(matrix) => path.segments().transform(matrix),
        Err(_) => path.segments(),
    };
    let mut start: Option<(f32, f32)> = None;
    let mut cursor: Option<(f32, f32)> = None;
    for segment in segments.iter() {
        let at = (segment.x().value, segment.y().value);
        match segment.segment_type() {
            PdfPathSegmentType::MoveTo => {
                start = Some(at);
                cursor = Some(at);
            }
            PdfPathSegmentType::LineTo => {
                if let Some(previous) = cursor {
                    push_segment(rules, height, previous, at);
                }
                cursor = Some(at);
                if segment.is_close() {
                    if let Some(origin) = start {
                        push_segment(rules, height, at, origin);
                        cursor = Some(origin);
                    }
                }
            }
            PdfPathSegmentType::BezierTo | PdfPathSegmentType::Unknown => {
                cursor = Some(at);
            }
        }
    }
}

fn collect_objects<'a>(
    objects: impl Iterator<Item = PdfPageObject<'a>>,
    height: f32,
    rules: &mut Vec<RuledLine>,
    images: &mut Vec<PageImage>,
) {
    for object in objects {
        if let Some(path) = object.as_path_object() {
            collect_path(path, height, rules);
        } else if let Some(image) = object.as_image_object() {
            if let Ok(bounds) = object.bounds() {
                images.push(PageImage {
                    bbox: flip(
                        height,
                        bounds.left().value,
                        bounds.top().value,
                        bounds.right().value,
                        bounds.bottom().value,
                    ),
                    pixel_width: image
                        .width()
                        .ok()
                        .and_then(|w| u32::try_from(w).ok())
                        .unwrap_or(0),
                    pixel_height: image
                        .height()
                        .ok()
                        .and_then(|h| u32::try_from(h).ok())
                        .unwrap_or(0),
                });
            }
        }
    }
}

pub fn read_page(page: &PdfPage<'_>) -> RawPage {
    let width = page.width().value;
    let height = page.height().value;
    let chars = collect_chars(page, height);
    let mut rules = Vec::new();
    let mut images = Vec::new();
    collect_objects(page.objects().iter(), height, &mut rules, &mut images);
    RawPage {
        width,
        height,
        chars,
        rules,
        images,
    }
}
