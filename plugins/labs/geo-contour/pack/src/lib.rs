//! Traces the contours of a scanned map in the application.

#[cfg(test)]
mod tests;

use geo_contour::heights::Basis;
use geo_contour::ink::{Area, Ink};
use geo_contour::{ascii_grid, geojson, read, svg, Ask, Frame, Label};
use lattice_pack_sdk::{
    export_pack, input, read_all, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::Deserialize;
use serde_json::json;

const MOST_FILE: u64 = 64 * 1024 * 1024;

/// The pack.
#[derive(Debug, Default)]
pub struct GeoContour;

export_pack!(GeoContour);

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Lines {
    #[default]
    Auto,
    Dark,
    Colour,
}

#[derive(Deserialize)]
struct Part {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

#[derive(Deserialize)]
struct TraceInput {
    interval: f64,
    #[serde(default)]
    ink: Lines,
    colour: Option<[u8; 3]>,
    area: Option<Part>,
    #[serde(default)]
    labels: Vec<Label>,
    gap: Option<f64>,
    detail: Option<f64>,
    cell: Option<f64>,
    frame: Option<Frame>,
}

impl TraceInput {
    fn ask(self) -> PackResult<Ask> {
        let ink = match (self.ink, self.colour) {
            (Lines::Auto, None) => Ink::Auto,
            (Lines::Dark, None) => Ink::Dark,
            (Lines::Colour, Some(colour)) => Ink::Colour(colour),
            (Lines::Colour, None) => {
                return Err(PackError::invalid("name the colour of the contours").at("/colour"))
            }
            (_, Some(_)) => {
                return Err(PackError::invalid("a colour needs `ink` to be `colour`").at("/ink"))
            }
        };
        Ok(Ask {
            ink,
            area: self.area.map(|part| Area {
                left: part.left,
                top: part.top,
                width: part.width,
                height: part.height,
            }),
            interval: self.interval,
            labels: self.labels,
            gap: self.gap,
            detail: self.detail.unwrap_or(Ask::default().detail),
            cell: self.cell,
            frame: self.frame,
        })
    }
}

fn trace(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let ask = input::<TraceInput>(request)?.ask()?;
    let blob = request
        .blob("map")
        .ok_or_else(|| PackError::invalid("choose a picture of a map"))?;
    let png = read_all(host, blob, MOST_FILE)?;
    let map = read(&png, &ask, &mut |part, message| {
        host.progress(part, message);
        !host.cancelled()
    })
    .map_err(PackError::invalid)?;
    let heights: Vec<f64> = (0..map.lines.len())
        .filter_map(|index| map.height_of(index))
        .collect();
    let closed = map.lines.iter().filter(|line| line.closed).count();
    let unfinished = map.lines.iter().filter(|line| line.unfinished).count();
    let mut summary = json!({
        "width": map.width,
        "height": map.height,
        "lines": map.lines.len(),
        "closed_lines": closed,
        "unfinished_lines": unfinished,
        "crossings_found": map.tidied.found,
        "crossings_left": map.crossings,
        "lines_dropped": map.tidied.dropped,
        "heights": {
            "label": map.count(Basis::Label),
            "certain": map.count(Basis::Certain),
            "assumed": map.count(Basis::Assumed),
            "undecided": map.count(Basis::Undecided),
        },
        "labels": map.labels,
    });
    if !heights.is_empty() {
        summary["lowest"] = json!(heights.iter().copied().fold(f64::MAX, f64::min));
        summary["highest"] = json!(heights.iter().copied().fold(f64::MIN, f64::max));
    }
    if let Some(grid) = &map.grid {
        summary["grid"] = json!({ "columns": grid.columns, "rows": grid.rows });
    }
    let mut outcome = Outcome::json(summary)
        .with_file(
            "contours.geojson",
            "application/geo+json",
            geojson(&map).into_bytes(),
        )
        .with_file("contours.svg", "image/svg+xml", svg(&map).into_bytes());
    if let Some(grid) = &map.grid {
        outcome = outcome.with_file(
            "elevation.asc",
            "text/plain",
            ascii_grid(grid, &map).into_bytes(),
        );
    }
    Ok(outcome)
}

impl Pack for GeoContour {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "trace" => trace(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
