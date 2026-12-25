//! Slide decks whose text fits its place and whose claims name their sources.

use serde::{Deserialize, Serialize};

use crate::{RenderError, Result};

mod chart;
mod check;
mod fit;
mod pages;
mod write;

pub use check::{overflowing_text, Overflow};

pub const MAX_SLIDES: usize = 500;
pub const MAX_CATEGORIES: usize = 12;
pub const MAX_SERIES: usize = 4;
const MAX_LABEL_CHARS: usize = 24;

/// Where a claim comes from, as it was when the deck was made.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckSource {
    pub id: String,
    /// Names the version of the source that was read.
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub quote: String,
}

/// One line of a slide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub text: String,
    #[serde(default)]
    pub sources: Vec<DeckSource>,
    /// The numbers of the text that no source confirms. They are shown as undecided.
    #[serde(default)]
    pub undecided: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartKind {
    #[default]
    Bar,
    Line,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    #[serde(default)]
    pub kind: ChartKind,
    #[serde(default)]
    pub title: String,
    pub categories: Vec<String>,
    pub series: Vec<Series>,
    #[serde(default)]
    pub sources: Vec<DeckSource>,
    /// Values that no source confirms. They are named under the chart and not drawn.
    #[serde(default)]
    pub undecided: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeckSlide {
    #[serde(default)]
    pub title: String,
    /// The numbers of the title that no source confirms.
    #[serde(default)]
    pub title_undecided: Vec<String>,
    #[serde(default)]
    pub points: Vec<Point>,
    #[serde(default)]
    pub chart: Option<Chart>,
}

/// A finished presentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedDeck {
    pub bytes: Vec<u8>,
    /// How many slides it has, the cover and continuations included.
    pub slides: usize,
    /// How many slides were added because a text did not fit on one.
    pub continued: usize,
    /// The slide on which each slide that was asked for begins. The cover is slide 1.
    pub starts: Vec<usize>,
}

struct Words {
    undecided: &'static str,
    sources: &'static str,
    unsourced: &'static str,
    chart: &'static str,
}

const KOREAN: Words = Words {
    undecided: "확인 필요",
    sources: "출처",
    unsourced: "출처 없음",
    chart: "차트",
};
const ENGLISH: Words = Words {
    undecided: "unverified",
    sources: "Sources",
    unsourced: "no source",
    chart: "Chart",
};

fn words(title: &str, slides: &[DeckSlide]) -> &'static Words {
    let hangul = |text: &str| text.chars().any(|c| ('\u{ac00}'..='\u{d7a3}').contains(&c));
    let korean = hangul(title)
        || slides.iter().any(|slide| {
            hangul(&slide.title) || slide.points.iter().any(|point| hangul(&point.text))
        });
    if korean {
        &KOREAN
    } else {
        &ENGLISH
    }
}

/// Renders a deck with a cover, one title and body per slide, and notes that name every source.
///
/// Text is measured before it is placed. It is set smaller within the range of the master, and
/// what still does not fit goes on to a further slide, so nothing leaves its box. `undecided` names
/// the numbers of the title that no source confirms.
pub fn render_deck(
    title: &str,
    undecided: &[String],
    slides: &[DeckSlide],
) -> Result<RenderedDeck> {
    if slides.len() > MAX_SLIDES {
        return Err(RenderError::InvalidInput(format!(
            "a deck holds at most {MAX_SLIDES} slides"
        )));
    }
    for chart in slides.iter().filter_map(|slide| slide.chart.as_ref()) {
        chart::validate(chart)?;
    }
    let words = words(title, slides);
    let (pages, starts) = pages::paginate(title, undecided, slides, words);
    let bytes = write::write(&pages, words)?;
    if let Some(found) = overflowing_text(&bytes)?.first() {
        return Err(RenderError::Encoding(format!(
            "the text of slide {} does not fit",
            found.slide
        )));
    }
    Ok(RenderedDeck {
        bytes,
        slides: pages.len(),
        continued: pages.len().saturating_sub(slides.len() + 1),
        starts,
    })
}

#[cfg(test)]
mod tests;
