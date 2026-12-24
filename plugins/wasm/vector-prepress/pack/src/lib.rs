use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct VectorPrepress;

export_pack!(VectorPrepress);

use serde_json::json;
use vector_prepress as lib;
#[derive(Deserialize)]
struct Input {
    curve: [[f64; 2]; 4],
    t: f64,
}
impl Pack for VectorPrepress {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let bad = || PackError::invalid("invalid prepress input");

        if request.action == "paths" {
            let bytes = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(bad)?,
                16000000,
            )?;
            let r = lib::paths::read(&bytes).ok_or_else(bad)?;
            return Outcome::of(&json!({"result":r.paths,"warnings":r.warnings}));
        }

        if request.action == "boolean" {
            #[derive(Deserialize)]
            struct Paths {
                a: Vec<lib::Point>,
                b: Vec<lib::Point>,
                op: String,
            }
            let Paths { a, b, op } = input(request)?;
            let op = match op.as_str() {
                "union" => lib::Op::Union,
                "intersection" => lib::Op::Intersection,
                "difference" => lib::Op::Difference,
                "xor" => lib::Op::Xor,
                _ => return Err(bad()),
            };
            return Outcome::of(&json!({"result":lib::polygons(a,b,op).ok_or_else(bad)?}));
        }
        if matches!(request.action.as_str(), "inspect" | "separate") {
            let icc = lattice_pack_sdk::read_all(
                host,
                request.blob("profile").ok_or_else(bad)?,
                16000000,
            )?;
            if request.action == "inspect" {
                #[derive(Deserialize)]
                struct Settings {
                    channels: [bool; 4],
                    bleed: [u32; 4],
                    required: u32,
                    marks: bool,
                    white: bool,
                }
                let Settings {
                    channels,
                    bleed,
                    required,
                    marks,
                    white,
                } = input(request)?;
                return Outcome::of(
                    &json!({"result":lib::inspect(&icc,channels,bleed,required,marks,white).iter().map(|p|format!("{p:?}")).collect::<Vec<_>>()}),
                );
            }
            #[derive(Deserialize)]
            struct Colors {
                rgb: Vec<[u8; 3]>,
            }
            let colors: Colors = input(request)?;
            return Outcome::of(
                &json!({"result":lib::separate(&icc,&colors.rgb).ok_or_else(bad)?}),
            );
        }

        if request.action != "split" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { curve, t } = input(request)?;
        let invalid = || PackError::invalid("invalid vector-prepress input");
        Outcome::of(&json!({"result":lib::split(curve,t).ok_or_else(invalid)?}))
    }
}
