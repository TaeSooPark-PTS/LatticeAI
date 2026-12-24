use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct FlamegraphDiff;

export_pack!(FlamegraphDiff);

use flamegraph_diff as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    commit: String,
}
impl Pack for FlamegraphDiff {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "pprof" {
            let bad = || PackError::invalid("invalid pprof");
            let data = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(bad)?,
                16000000,
            )?;
            let metric = request.input["metric"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(bad)?;
            return Outcome::of(&json!({"result":lib::pprof(&data,metric).ok_or_else(bad)?}));
        }

        if !matches!(request.action.as_str(), "compare" | "regressions" | "svg") {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { commit } = input(request)?;
        let invalid = || PackError::invalid("invalid flamegraph-diff input");
        let before = lattice_pack_sdk::read_all(
            host,
            request.blob("before").ok_or_else(invalid)?,
            16000000,
        )?;

        let after =
            lattice_pack_sdk::read_all(host, request.blob("after").ok_or_else(invalid)?, 16000000)?;

        let mut warnings = vec![];
        let mut profile = |slot: &str, bytes: &[u8]| -> PackResult<lib::Profile> {
            if let Some(m) = request.input["metric"].as_u64() {
                return lib::pprof(bytes, usize::try_from(m).map_err(|_| invalid())?)
                    .ok_or_else(invalid);
            }
            let mut data = lib::Profile::new();
            for (index, line) in std::str::from_utf8(bytes)
                .map_err(|_| invalid())?
                .lines()
                .enumerate()
            {
                if let Some(row) = lib::collapsed(line).filter(|r| !r.is_empty()) {
                    for (k, v) in row {
                        *data.entry(k).or_default() += v
                    }
                } else {
                    warnings.push(json!({"slot":slot,"index":index,"reason":"invalid stack count"}))
                }
            }
            if data.is_empty() {
                return Err(invalid());
            }
            Ok(data)
        };
        let before = profile("before", &before)?;
        let after = profile("after", &after)?;

        let f = if request.action == "regressions" {
            lib::regressions
        } else {
            lib::diff
        };
        let rows = f(&before, &after, &commit).ok_or_else(invalid)?;
        let mut out = Outcome::of(&json!({"result":rows}))?;
        if !warnings.is_empty() {
            out.output["warnings"] = json!(warnings)
        }
        if request.action == "svg" {
            let mut svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="960" height="{}">"#,
                rows.len() * 24 + 8
            );
            let max = rows.iter().map(|v| v.1.unsigned_abs()).max().unwrap_or(1);
            for (i, (name, n, _)) in rows.iter().enumerate() {
                let label = name
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                let color = if *n > 0 { "salmon" } else { "lightgreen" };
                let w = n.unsigned_abs() as f64 / max as f64 * 940.;
                svg.push_str(&format!(r#"<g transform="translate(4 {})"><rect width="{w}" height="22" fill="{color}"/><text y="16">{label} {n:+}</text></g>"#,i*24));
            }
            svg.push_str("</svg>");
            out = out.with_file("diff.svg", "image/svg+xml", svg.into_bytes())
        }
        Ok(out)
    }
}
