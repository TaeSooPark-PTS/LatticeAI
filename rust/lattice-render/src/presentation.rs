use crate::deck::{render_deck, DeckSlide, Point};
use crate::{Result, Slide};

/// Renders plain slides. Text that does not fit is set smaller or goes on to a further slide.
pub fn render_pptx(title: &str, slides: &[Slide]) -> Result<Vec<u8>> {
    let slides: Vec<DeckSlide> = slides
        .iter()
        .map(|slide| DeckSlide {
            title: slide.title.clone(),
            points: slide
                .bullets
                .iter()
                .map(|text| Point {
                    text: text.clone(),
                    ..Point::default()
                })
                .collect(),
            ..DeckSlide::default()
        })
        .collect();
    Ok(render_deck(title, &[], &slides)?.bytes)
}
