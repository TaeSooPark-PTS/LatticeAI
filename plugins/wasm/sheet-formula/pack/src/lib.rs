use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct SheetFormula;

export_pack!(SheetFormula);

use serde_json::json;
use sheet_formula as lib;
#[derive(Deserialize)]
struct Input {
    function: String,
    values: Vec<f64>,
}
impl Pack for SheetFormula {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let bad = || PackError::invalid("invalid workbook input");
        if request.action == "sensitivity" {
            #[derive(Deserialize)]
            struct Axis {
                function: String,
                base: Vec<f64>,
                axis: usize,
                values: Vec<f64>,
            }
            let a: Axis = input(request)?;
            return Outcome::of(
                &json!({"result":lib::sensitivity(&a.function,&a.base,a.axis,&a.values).ok_or_else(bad)?}),
            );
        }
        if matches!(request.action.as_str(), "evaluate" | "table") {
            #[derive(Deserialize)]
            struct Book {
                cells: Vec<(lib::Cell, String)>,
            }
            let book: Book = input(request)?;
            let cells: Vec<_> = book.cells.iter().map(|(c, s)| (*c, s.as_str())).collect();
            if request.action == "table" {
                #[derive(Deserialize)]
                struct Grid {
                    output: lib::Cell,
                    x: (lib::Cell, Vec<f64>),
                    y: (lib::Cell, Vec<f64>),
                }
                let Grid { output, x, y } = input(request)?;
                if x.1.is_empty() || y.1.is_empty() || x.1.len().saturating_mul(y.1.len()) > 256 {
                    return Err(bad());
                }
                return Outcome::of(
                    &json!({"result":lib::table(&cells,output,(x.0,&x.1),(y.0,&y.1)).map_err(PackError::invalid)?}),
                );
            }
            #[derive(Deserialize)]
            struct Targets {
                outputs: Vec<lib::Cell>,
            }
            let targets: Targets = input(request)?;
            let values = lib::evaluate(&cells, &targets.outputs).map_err(PackError::invalid)?;
            return Outcome::of(
                &json!({"result":values.into_iter().map(|v|match v{lib::Value::Number(n)=>json!(n),lib::Value::Boolean(b)=>json!(b),lib::Value::String(s)=>json!(s),lib::Value::None=>json!(null)}).collect::<Vec<_>>() }),
            );
        }

        if request.action != "calculate" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { function, values } = input(request)?;
        let invalid = || PackError::invalid(format!("unsupported or invalid function {function}"));
        Outcome::of(&json!({"result":lib::calculate(&function,&values).ok_or_else(invalid)?}))
    }
}
