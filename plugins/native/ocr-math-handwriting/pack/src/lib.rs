//! Reads handwriting and formulas out of pictures of page regions. The pack gets nothing but these
//! pictures; the models run in the shared inference process of the application.

pub mod latex;
pub mod model;
pub mod picture;
pub mod score;

use lattice_pack_sdk::{
    input, read_all, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::model::{Formulas, Reading, Writing};
use crate::picture::{Area, Picture};

const MOST_BYTES: u64 = 32 << 20;

/// The pack.
#[derive(Debug, Default)]
pub struct Ocr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Writing,
    Formula,
}

/// Rectangle in points on the page, with the origin at the bottom left.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Place {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

#[derive(Deserialize)]
struct Region {
    kind: Kind,
    page: u32,
    bbox: Place,
}

#[derive(Deserialize)]
struct ReadInput {
    regions: Vec<Region>,
    #[serde(default = "usual_confidence")]
    least_confidence: f32,
}

fn usual_confidence() -> f32 {
    0.8
}

fn checkpoint(host: &dyn Host) -> PackResult<()> {
    if host.cancelled() {
        return Err(PackError::new(
            ErrorCode::Cancelled,
            "the reading was cancelled",
        ));
    }
    Ok(())
}

impl Region {
    /// Where a part of the picture lies on the page.
    fn place(&self, picture: &Picture, area: &Area) -> Place {
        let across = (self.bbox.x1 - self.bbox.x0) / picture.width as f64;
        let down = (self.bbox.y1 - self.bbox.y0) / picture.height as f64;
        let rounded = |value: f64| (value * 100.0).round() / 100.0;
        Place {
            x0: rounded(self.bbox.x0 + area.across.start as f64 * across),
            y0: rounded(self.bbox.y1 - area.down.end as f64 * down),
            x1: rounded(self.bbox.x0 + area.across.end as f64 * across),
            y1: rounded(self.bbox.y1 - area.down.start as f64 * down),
        }
    }
}

fn read(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: ReadInput = input(request)?;
    let pictures: Vec<_> = request
        .blobs
        .iter()
        .filter(|blob| blob.slot == "regions")
        .collect();
    if pictures.len() != input.regions.len() {
        return Err(PackError::invalid("every picture needs its place on the page").at("/regions"));
    }
    for (number, region) in input.regions.iter().enumerate() {
        if region.bbox.x1 <= region.bbox.x0 || region.bbox.y1 <= region.bbox.y0 {
            return Err(
                PackError::invalid("the rectangle is empty").at(format!("/regions/{number}/bbox"))
            );
        }
    }
    let (mut writing, mut formulas) = (None, None);
    let mut blocks = Vec::new();
    let mut unsure = 0;
    for (number, (region, blob)) in input.regions.iter().zip(&pictures).enumerate() {
        checkpoint(host)?;
        host.progress((number * 1_000 / pictures.len()) as u32, "reading");
        let at = |error: PackError| error.at(format!("/inputs/regions/{number}"));
        let picture = Picture::open(&read_all(host, blob, MOST_BYTES)?).map_err(at)?;
        let lines = picture.lines();
        if lines.is_empty() {
            continue;
        }
        let mut add = |kind: &str,
                       field: &str,
                       area: &Area,
                       reading: Reading,
                       mut problem: Option<String>| {
            if problem.is_none() && reading.confidence < input.least_confidence {
                problem = Some("the model was not sure".into());
            }
            unsure += usize::from(problem.is_some());
            let mut block = json!({
                "type": kind,
                "region": number,
                "page": region.page,
                "bbox": region.place(&picture, area),
                "confidence": (f64::from(reading.confidence) * 1_000.0).round() / 1_000.0,
                "needs_review": problem.is_some(),
            });
            block[field] = reading.text.into();
            if let Some(problem) = problem {
                block["problem"] = problem.into();
            }
            blocks.push(block);
        };
        match region.kind {
            Kind::Writing => {
                if writing.is_none() {
                    writing = Some(Writing::load(host)?);
                }
                for line in lines {
                    checkpoint(host)?;
                    if let Some(model) = &writing {
                        let reading = model.read(host, &picture, line.clone())?;
                        let empty = reading
                            .text
                            .is_empty()
                            .then(|| "nothing was recognized".into());
                        add("text", "text", &line, reading, empty);
                    }
                }
            }
            Kind::Formula => {
                if formulas.is_none() {
                    formulas = Some(Formulas::load(host)?);
                }
                if let Some(model) = &formulas {
                    let reading = model.read(host, &picture, || checkpoint(host))?;
                    let problem = if reading.unfinished {
                        Some("the formula is too long".into())
                    } else {
                        latex::problem(&reading.text)
                    };
                    add("math", "latex", &picture.whole(), reading, problem);
                }
            }
        }
    }
    Ok(Outcome::json(
        json!({"blocks": blocks, "needs_review": unsure}),
    ))
}

#[derive(Deserialize)]
struct Pair {
    kind: Kind,
    reference: String,
    found: String,
}

#[derive(Deserialize)]
struct ScoreInput {
    pairs: Vec<Pair>,
}

/// Compares all pairs, with the signs of a formula as `signs` finds them.
fn compared(pairs: &[Pair], signs: fn(&str) -> Vec<&str>) -> Value {
    let (mut wrong, mut count, mut exact) = (0, 0, 0);
    let mut formulas = Vec::new();
    for pair in pairs {
        let signs_of = |text: &str| -> Vec<char> {
            match pair.kind {
                Kind::Writing => text
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .collect(),
                Kind::Formula => signs(text).concat().chars().collect(),
            }
        };
        let (reference, found) = (signs_of(&pair.reference), signs_of(&pair.found));
        wrong += score::distance(&reference, &found);
        count += reference.len();
        exact += usize::from(reference == found);
        if pair.kind == Kind::Formula {
            formulas.push((signs(&pair.reference), signs(&pair.found)));
        }
    }
    let rounded = |value: f64| (value * 10_000.0).round() / 10_000.0;
    let mut result = json!({
        "character_error_rate": rounded(wrong as f64 / count.max(1) as f64),
        "exact": exact,
    });
    if !formulas.is_empty() {
        result["formula_bleu"] = rounded(score::bleu(&formulas)).into();
    }
    result
}

fn measure(input: &ScoreInput) -> Value {
    let mut result = compared(&input.pairs, latex::tokens);
    result["pairs"] = input.pairs.len().into();
    if input.pairs.iter().any(|pair| pair.kind == Kind::Formula) {
        result["as_seen"] = compared(&input.pairs, latex::seen);
    }
    result
}

#[derive(Deserialize)]
struct CheckInput {
    latex: String,
}

impl Pack for Ocr {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "read" => read(host, request),
            "check" => {
                let CheckInput { latex } = input(request)?;
                let problem = latex::problem(&latex);
                let mut output = json!({"whole": problem.is_none()});
                if let Some(problem) = problem {
                    output["problem"] = problem.into();
                }
                Ok(Outcome::json(output))
            }
            "score" => Ok(Outcome::json(measure(&input(request)?))),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
