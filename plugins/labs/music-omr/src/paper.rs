//! Opens PDF files, and draws their pages as pictures to read.

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};

use crate::page::Picture;
use crate::Problem;

/// Dots to an inch of a page that is drawn. Staff lines are then about 14 pixels apart.
const DOTS: f32 = 200.0;
/// Pixels of the longer side of a drawn page.
const LONGEST: f32 = 4_200.0;

/// A PDF file.
pub struct Paper(Pdf);

impl Paper {
    pub fn is(bytes: &[u8]) -> bool {
        bytes[..bytes.len().min(1_024)]
            .windows(5)
            .any(|own| own == b"%PDF-")
    }

    pub fn open(bytes: Vec<u8>) -> Result<Self, Problem> {
        let broken = |_| Problem::Unreadable("the PDF is damaged or locked".into());
        Pdf::new(bytes).map(Self).map_err(broken)
    }

    pub fn pages(&self) -> usize {
        self.0.pages().len()
    }

    /// Draws a page; the first one is 0.
    pub fn draw(&self, page: usize) -> Result<Picture, Problem> {
        let own = self.0.pages().get(page).ok_or_else(|| {
            let error = format!("the PDF has {} pages", self.pages());
            Problem::Unreadable(error)
        })?;
        let (wide, high) = own.render_dimensions();
        if !(wide > 1.0 && high > 1.0) {
            return Err(Problem::Unreadable("the page has no size".into()));
        }
        let scale = (DOTS / 72.0).min(LONGEST / wide.max(high));
        let settings = PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        };
        let drawn = render(
            own,
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &settings,
        );
        let (wide, high) = (usize::from(drawn.width()), usize::from(drawn.height()));
        Picture::shades(wide, high, drawn.data_as_u8_slice(), 4)
    }
}
