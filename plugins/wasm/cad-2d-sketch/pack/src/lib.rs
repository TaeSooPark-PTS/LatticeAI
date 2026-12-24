use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct Cad2dSketch;

export_pack!(Cad2dSketch);

use cad_2d_sketch as lib;
use serde_json::json;
impl Pack for Cad2dSketch {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if matches!(request.action.as_str(), "solve" | "export" | "diagnose") {
            #[derive(serde::Deserialize)]
            struct Sketch {
                points: Vec<lib::Point>,
                segments: Option<Vec<[usize; 2]>>,
                unit: String,
                #[serde(default)]
                constraints: Vec<lib::Constraint>,
                #[serde(default)]
                circles: Vec<(usize, f64)>,
                #[serde(default)]
                arcs: Vec<(usize, f64, f64, f64)>,
            }
            let Sketch {
                mut points,
                segments,
                unit,
                constraints,
                mut circles,
                mut arcs,
            } = lattice_pack_sdk::input(request)?;
            let scale = match unit.as_str() {
                "mm" => 1.,
                "cm" => 10.,
                "inch" => 25.4,
                _ => return Err(PackError::invalid("unknown unit")),
            };
            if points.len() < 2 || points.len() > 128 || constraints.len() > 256 {
                return Err(PackError::invalid("invalid sketch size"));
            }
            if request.action == "diagnose" {
                let (state, freedom, redundant) = match lib::solve(points.clone(), &constraints) {
                    Some(v) => (
                        if v.redundant > 0 {
                            "redundant"
                        } else if v.freedom > 0 {
                            "underconstrained"
                        } else {
                            "determined"
                        },
                        Some(v.freedom),
                        Some(v.redundant),
                    ),
                    None => ("inconsistent_or_unsolved", None, None),
                };
                let mut result = json!({"state":state,"freedom":freedom,"redundant":redundant});
                if freedom.is_none() {
                    let mut indices = (0..constraints.len()).collect::<Vec<_>>();
                    for index in (0..constraints.len()).rev() {
                        let subset = indices
                            .iter()
                            .filter(|&&i| i != index)
                            .map(|&i| constraints[i])
                            .collect::<Vec<_>>();
                        if lib::solve(points.clone(), &subset).is_none() {
                            indices.remove(index);
                        }
                    }
                    result["conflicts"] = json!(indices);
                }
                return Outcome::of(&json!({"result":result}));
            }
            let solution = lib::solve(points, &constraints)
                .ok_or_else(|| PackError::invalid("inconsistent constraints"))?;
            points = solution.points;
            for v in points.iter_mut().flatten() {
                *v *= scale;
                if !v.is_finite() {
                    return Err(PackError::invalid("dimension overflow"));
                }
            }
            if request.action == "solve" {
                return Outcome::of(
                    &json!({"result":{"mm":points,"freedom":solution.freedom,"redundant":solution.redundant}}),
                );
            }
            for rule in &constraints {
                if let lib::Constraint::Tangent(i, j, a, b) = *rule {
                    for circle in [(i, a), (j, b)] {
                        if !circles.contains(&circle) {
                            circles.push(circle)
                        }
                    }
                }
            }
            for c in &mut circles {
                c.1 *= scale
            }
            for a in &mut arcs {
                a.1 *= scale
            }
            let (dxf, svg) =
                lib::geometry_with_segments(&points, &circles, &arcs, segments.as_deref())
                    .ok_or_else(|| PackError::invalid("invalid curve"))?;
            return Ok(Outcome::of(&json!({"result":points.len()}))?
                .with_file("sketch.dxf", "image/vnd.dxf", dxf.into_bytes())
                .with_file("sketch.svg", "image/svg+xml", svg.into_bytes()));
        }

        if request.action != "lines" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid cad-2d-sketch input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        Outcome::of(&json!({"result":lib::lines(document).ok_or_else(invalid)?}))
    }
}
