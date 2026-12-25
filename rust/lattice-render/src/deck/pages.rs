//! Decides what goes on which slide and how large it is set.

use super::fit::{cut, largest, paragraph_height, points, Frame};
use super::{Chart, DeckSlide, DeckSource, Point, Words};

pub(super) const COVER_TITLE: Frame = Frame::new(914_400, 2_200_000, 10_363_200, 2_400_000);
pub(super) const TITLE: Frame = Frame::new(685_800, 420_000, 10_820_400, 1_130_000);
pub(super) const BODY: Frame = Frame::new(685_800, 1_700_000, 10_820_400, 4_700_000);
pub(super) const HALF: Frame = Frame::new(685_800, 1_700_000, 5_100_000, 4_700_000);
pub(super) const CHART: Frame = Frame::new(6_100_000, 1_700_000, 5_406_200, 4_700_000);
/// The room that a bullet takes before its text.
pub(super) const INDENT: i64 = 285_750;

const COVER_SIZES: [u32; 5] = [44, 40, 36, 32, 28];
const TITLE_SIZES: [u32; 5] = [32, 30, 28, 26, 24];
const BODY_SIZES: [u32; 4] = [24, 22, 20, 18];
/// The size of a text that goes on over several slides.
const FLOWING: u32 = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Cover,
    Text,
    Chart,
    TextAndChart,
}

#[derive(Debug, Clone)]
pub(super) struct Line {
    pub text: String,
    /// What follows the text to say that a part of it is undecided.
    pub mark: String,
}

impl Line {
    fn whole(&self) -> String {
        format!("{}{}", self.text, self.mark)
    }
}

/// What the notes say about one line of the slide.
#[derive(Debug, Clone)]
pub(super) struct Origin {
    pub claim: String,
    pub sources: Vec<DeckSource>,
    pub undecided: Vec<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Page {
    pub layout: Layout,
    pub title: String,
    pub title_size: u32,
    pub lines: Vec<Line>,
    pub size: u32,
    pub chart: Option<Chart>,
    pub origins: Vec<Origin>,
}

fn mark(undecided: &[String], words: &Words) -> String {
    if undecided.is_empty() {
        String::new()
    } else {
        format!(" [{}: {}]", words.undecided, undecided.join(", "))
    }
}

/// Says after a title that a number of it is undecided. The notes name the number.
fn title_mark(undecided: &[String], words: &Words) -> String {
    if undecided.is_empty() {
        String::new()
    } else {
        format!(" [{}]", words.undecided)
    }
}

fn title_origin(title: &str, undecided: &[String]) -> Option<Origin> {
    (!undecided.is_empty()).then(|| Origin {
        claim: title.to_string(),
        sources: Vec::new(),
        undecided: undecided.to_vec(),
    })
}

/// A title that fits, its size, and the whole title when it had to be cut.
fn fitted_title(title: &str, suffix: &str, frame: Frame, sizes: &[u32]) -> (String, u32, bool) {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let (width, height) = (points(frame.width), points(frame.height));
    let whole = format!("{title}{suffix}");
    if let Some(size) = largest(std::slice::from_ref(&whole), sizes, width, height) {
        return (whole, size, false);
    }
    let size = sizes.last().copied().unwrap_or(FLOWING);
    let ending = format!("…{suffix}");
    let mut kept = cut(&title, f64::from(size), width, height).0.to_string();
    while !kept.is_empty()
        && paragraph_height(&format!("{kept}{ending}"), f64::from(size), width) > height
    {
        kept.pop();
    }
    (format!("{}{ending}", kept.trim_end()), size, true)
}

/// Divides lines among slides so that each part fits `frame`.
fn flow(lines: &[Line], frame: Frame) -> Vec<(Vec<Line>, u32, Vec<usize>)> {
    let (width, height) = (points(frame.width - INDENT), points(frame.height));
    let texts: Vec<String> = lines.iter().map(Line::whole).collect();
    if let Some(size) = largest(&texts, &BODY_SIZES, width, height) {
        return vec![(lines.to_vec(), size, (0..lines.len()).collect())];
    }
    let size = f64::from(FLOWING);
    let mut parts = Vec::new();
    let (mut part, mut from, mut used) = (Vec::new(), Vec::new(), 0.0);
    for (index, line) in lines.iter().enumerate() {
        let mut rest = line.clone();
        loop {
            let need = paragraph_height(&rest.whole(), size, width);
            if used + need <= height {
                used += need;
                part.push(rest);
                from.push(index);
                break;
            }
            if part.is_empty() {
                let whole = rest.whole();
                let (head, tail) = cut(&whole, size, width, height);
                let (head, tail) = (head.to_string(), tail.to_string());
                part.push(Line {
                    text: head,
                    mark: String::new(),
                });
                from.push(index);
                rest = Line {
                    text: tail,
                    mark: String::new(),
                };
            }
            parts.push((
                std::mem::take(&mut part),
                FLOWING,
                std::mem::take(&mut from),
            ));
            used = 0.0;
        }
    }
    parts.push((part, FLOWING, from));
    parts
}

fn origin(point: &Point) -> Option<Origin> {
    (!point.sources.is_empty() || !point.undecided.is_empty()).then(|| Origin {
        claim: point.text.clone(),
        sources: point.sources.clone(),
        undecided: point.undecided.clone(),
    })
}

pub(super) fn paginate(
    title: &str,
    undecided: &[String],
    slides: &[DeckSlide],
    words: &Words,
) -> (Vec<Page>, Vec<usize>) {
    let mark = title_mark(undecided, words);
    let (cover, size, cut_cover) = fitted_title(title, &mark, COVER_TITLE, &COVER_SIZES);
    let mut pages = vec![Page {
        layout: Layout::Cover,
        title: cover,
        title_size: size,
        lines: Vec::new(),
        size: FLOWING,
        chart: None,
        origins: title_origin(title, undecided).into_iter().collect(),
    }];
    if cut_cover {
        let whole = DeckSlide {
            points: vec![Point {
                text: title.to_string(),
                ..Point::default()
            }],
            ..DeckSlide::default()
        };
        pages.extend(spread(&whole, words));
    }
    let mut starts = Vec::with_capacity(slides.len());
    for slide in slides {
        starts.push(pages.len() + 1);
        pages.extend(spread(slide, words));
    }
    (pages, starts)
}

fn spread(slide: &DeckSlide, words: &Words) -> Vec<Page> {
    let mut points: Vec<Point> = slide.points.clone();
    let title_mark = title_mark(&slide.title_undecided, words);
    if fitted_title(
        &slide.title,
        &format!("{title_mark} (99/99)"),
        TITLE,
        &TITLE_SIZES,
    )
    .2
    {
        points.insert(
            0,
            Point {
                text: slide.title.clone(),
                ..Point::default()
            },
        );
    }
    let mut origins: Vec<Option<Origin>> = points.iter().map(origin).collect();
    let mut lines: Vec<Line> = points
        .iter()
        .map(|point| Line {
            text: point.text.clone(),
            mark: mark(&point.undecided, words),
        })
        .collect();
    if let Some(chart) = &slide.chart {
        let title = if chart.title.is_empty() {
            words.chart
        } else {
            &chart.title
        };
        if !chart.undecided.is_empty() {
            lines.push(Line {
                text: title.to_string(),
                mark: mark(&chart.undecided, words),
            });
        }
        origins.push(Some(Origin {
            claim: format!("{}: {title}", words.chart),
            sources: chart.sources.clone(),
            undecided: chart.undecided.clone(),
        }));
    }
    let frame = if slide.chart.is_some() { HALF } else { BODY };
    let parts = flow(&lines, frame);
    let total = parts.len();
    let mut pages = Vec::with_capacity(total);
    for (number, (lines, size, from)) in parts.into_iter().enumerate() {
        let suffix = if total > 1 {
            format!("{title_mark} ({}/{total})", number + 1)
        } else {
            title_mark.clone()
        };
        let (title, title_size, _) = fitted_title(&slide.title, &suffix, TITLE, &TITLE_SIZES);
        let chart = slide.chart.clone().filter(|_| number == 0);
        let layout = match (&chart, lines.is_empty()) {
            (Some(_), true) => Layout::Chart,
            (Some(_), false) => Layout::TextAndChart,
            (None, _) => Layout::Text,
        };
        let mut told: Vec<Origin> = title_origin(&slide.title, &slide.title_undecided)
            .filter(|_| number == 0)
            .into_iter()
            .chain(
                from.iter()
                    .filter_map(|index| origins.get(*index).cloned().flatten()),
            )
            .collect();
        if chart.is_some() && from.last() != Some(&(origins.len() - 1)) {
            told.extend(origins.last().cloned().flatten());
        }
        pages.push(Page {
            layout,
            title,
            title_size,
            lines,
            size,
            chart,
            origins: told,
        });
    }
    pages
}
