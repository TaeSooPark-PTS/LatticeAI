//! Writes a map as GeoJSON, as a drawing and as a grid of heights.

use std::fmt::Write;

use serde_json::json;

use crate::heights::Basis;
use crate::tidy::{Place, PARTS};
use crate::{Frame, Grid, Map};

fn world(frame: Frame, (x, y): Place) -> [f64; 2] {
    let at = |value: i64| value as f64 / PARTS as f64 * frame.pixel;
    let round = |value: f64| (value * 1e7).round() / 1e7;
    [round(frame.left + at(x)), round(frame.top - at(y))]
}

fn name(basis: Basis) -> &'static str {
    match basis {
        Basis::Label => "label",
        Basis::Certain => "certain",
        Basis::Assumed => "assumed",
        Basis::Undecided => "undecided",
    }
}

/// The contours as GeoJSON. A height that is only assumed says so.
pub fn geojson(map: &Map) -> String {
    let mut text = String::from("{\"type\":\"FeatureCollection\",\"features\":[\n");
    for (index, line) in map.lines.iter().enumerate() {
        let mut places: Vec<[f64; 2]> = line
            .places
            .iter()
            .map(|place| world(map.frame, *place))
            .collect();
        if line.closed {
            places.push(places[0]);
        }
        let gaps: Vec<[f64; 2]> = line.gaps.iter().map(|at| world(map.frame, *at)).collect();
        let feature = json!({
            "type": "Feature",
            "properties": {
                "elevation": map.height_of(index),
                "basis": name(map.heights[index].basis),
                "closed": line.closed,
                "unfinished": line.unfinished,
                "closed_gaps": gaps,
            },
            "geometry": { "type": "LineString", "coordinates": places },
        });
        if index > 0 {
            text.push_str(",\n");
        }
        text.push_str(&feature.to_string());
    }
    text.push_str("\n]}\n");
    text
}

/// The contours as a drawing. Every fifth one is thicker, and doubtful ones are dashed.
pub fn svg(map: &Map) -> String {
    let mut text = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {0} {1}\" width=\"{0}\" height=\"{1}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#fffdf8\"/>\n\
         <g fill=\"none\" stroke-linejoin=\"round\" stroke-linecap=\"round\">\n",
        map.width, map.height
    );
    let part = PARTS as f64;
    for (index, line) in map.lines.iter().enumerate() {
        let height = map.height_of(index);
        let thick = height.is_some_and(|h| {
            let fifth = h / map.interval / 5.0;
            (fifth - fifth.round()).abs() < 1e-6
        });
        let (colour, dash) = match map.heights[index].basis {
            Basis::Label | Basis::Certain => ("#8a4b1f", ""),
            Basis::Assumed => ("#8a4b1f", " stroke-dasharray=\"6 3\""),
            Basis::Undecided => ("#c0362c", " stroke-dasharray=\"2 3\""),
        };
        let _ = write!(
            text,
            "<path stroke=\"{colour}\" stroke-width=\"{}\"{dash} d=\"M",
            if thick { 2.2 } else { 1.1 }
        );
        for (k, (x, y)) in line.places.iter().enumerate() {
            let _ = write!(
                text,
                "{}{:.2} {:.2}",
                if k == 0 { "" } else { "L" },
                *x as f64 / part,
                *y as f64 / part
            );
        }
        text.push_str(if line.closed { "Z\"" } else { "\"" });
        match height {
            Some(height) => {
                let _ = writeln!(text, "><title>{height}</title></path>");
            }
            None => text.push_str("/>\n"),
        }
    }
    text.push_str("</g>\n</svg>\n");
    text
}

/// The heights as an ESRI ASCII grid, which map programs open.
pub fn ascii_grid(grid: &Grid, map: &Map) -> String {
    let size = grid.cell * map.frame.pixel;
    let mut text = format!(
        "ncols {}\nnrows {}\nxllcorner {}\nyllcorner {}\ncellsize {}\nNODATA_value -99999\n",
        grid.columns,
        grid.rows,
        map.frame.left,
        map.frame.top - grid.rows as f64 * size,
        size
    );
    for row in grid.heights.chunks_exact(grid.columns) {
        for (index, value) in row.iter().enumerate() {
            let gap = if index == 0 { "" } else { " " };
            let _ = write!(text, "{gap}{value:.2}");
        }
        text.push('\n');
    }
    text
}
