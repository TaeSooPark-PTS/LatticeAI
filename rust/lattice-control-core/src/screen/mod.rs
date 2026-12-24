//! Hides secrets on the screen and keeps its text apart from instructions.
//!
//! [`ScreenSlots::scan`] takes the text that recognition or the accessibility
//! tree found, hides passwords, card numbers, tokens and personal numbers, and
//! puts the rest into [`DataSlot`]s. A slot only holds data: it has no way to
//! become an action, a lease or an approval. [`ScreenSlots::mask`] paints the
//! same places over before a frame leaves this process.
//!
//! Finding a secret or a copied instruction relies on patterns and can miss
//! one. What an action may do is decided by the lease and its grade alone.

mod secrets;
mod slots;

use std::fmt;

use lattice_harness_api::computer::LogicalRect;

use crate::coords::{frame_rect, PixelRect};
use crate::frame::Frame;

pub use secrets::SecretKind;
pub use slots::{CallOrigin, DataSlot, SlotOrigin};

const COVER: [u8; 4] = [0, 0, 0, 255];
/// Points added around a hidden place, because recognized frames are tight.
const MARGIN: f64 = 3.0;

/// How a text was read from the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextSource {
    /// Characters recognized in pixels. Digits may be mistaken for letters.
    Recognized,
    Accessibility,
}

/// One piece of text with its place on the screen.
#[derive(Clone, PartialEq)]
pub struct TextRegion {
    pub text: String,
    pub frame: LogicalRect,
    pub window: u64,
    pub source: TextSource,
    /// The control says that its content is secret.
    pub secure: bool,
}

impl fmt::Debug for TextRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextRegion")
            .field("chars", &self.text.chars().count())
            .field("frame", &self.frame)
            .field("window", &self.window)
            .field("source", &self.source)
            .field("secure", &self.secure)
            .finish()
    }
}

/// A place that must not be seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecretMask {
    pub kind: SecretKind,
    pub frame: LogicalRect,
}

/// The text of one look at the screen, without its secrets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenSlots {
    slots: Vec<DataSlot>,
    masks: Vec<SecretMask>,
}

/// A frame whose known secrets are painted over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskedFrame(Frame);

impl MaskedFrame {
    pub fn frame(&self) -> &Frame {
        &self.0
    }

    pub fn into_frame(self) -> Frame {
        self.0
    }
}

fn is_drawable(rect: LogicalRect) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|value| value.is_finite())
        && rect.width > 0.0
        && rect.height > 0.0
}

impl ScreenSlots {
    /// Hides the secrets of `regions` and stores what is left.
    pub fn scan(regions: &[TextRegion]) -> Self {
        let hidden = slots::hidden_spans(regions);
        let mut found = Self::default();
        for (index, (region, spans)) in regions.iter().zip(hidden).enumerate() {
            let id = u32::try_from(index).unwrap_or(u32::MAX);
            for finding in &spans {
                let mask = SecretMask {
                    kind: finding.kind,
                    frame: region.frame,
                };
                if !found.masks.contains(&mask) {
                    found.masks.push(mask);
                }
            }
            found.slots.push(DataSlot::new(id, region, &spans));
        }
        found
    }

    pub fn slots(&self) -> &[DataSlot] {
        &self.slots
    }

    pub fn masks(&self) -> &[SecretMask] {
        &self.masks
    }

    /// Paints every hidden place of `frame`, which shows `region`.
    ///
    /// A secret whose place is unknown hides the whole frame.
    pub fn mask(&self, mut frame: Frame, region: LogicalRect) -> MaskedFrame {
        let (width, height) = (frame.width, frame.height);
        let whole = PixelRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        for mask in &self.masks {
            let place = mask.frame;
            if !is_drawable(place) || !is_drawable(region) {
                frame.fill(whole, COVER);
                break;
            }
            let wider = LogicalRect {
                x: place.x - MARGIN,
                y: place.y - MARGIN,
                width: place.width + 2.0 * MARGIN,
                height: place.height + 2.0 * MARGIN,
            };
            if let Some(rect) = frame_rect(region, width, height, wider) {
                frame.fill(rect, COVER);
            }
        }
        MaskedFrame(frame)
    }
}
