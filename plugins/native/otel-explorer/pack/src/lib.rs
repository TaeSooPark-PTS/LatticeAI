//! Explores OpenTelemetry data and logs on this computer: traces as waterfalls, errors in groups,
//! metrics over time and a search through logs.
//!
//! Everything that looks like a secret is hidden before any other part sees it, and nothing is
//! ever sent anywhere.

use lattice_pack_sdk::{input, Host, Outcome, Pack, PackError, PackResult, Request};

mod bars;
mod binary;
mod buckets;
mod clock;
mod collect;
mod errors;
mod export;
mod filter;
mod http;
mod input;
mod json;
mod level;
mod lines;
mod logs;
mod mask;
mod metrics;
mod model;
mod name;
mod names;
mod out;
mod picture;
mod record;
mod shape;
mod source;
mod stack;
mod text;
mod traces;
mod tree;
mod waterfall;
mod wire;
mod write;

#[derive(Default)]
pub struct OtelExplorer;

impl Pack for OtelExplorer {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "traces" => traces::traces(host, request, &input(request)?),
            "waterfall" => waterfall::waterfall(host, request, &input(request)?),
            "errors" => errors::errors(host, request, &input(request)?),
            "metrics" => metrics::metrics(host, request, &input(request)?),
            "logs" => logs::logs(host, request, &input(request)?),
            "export" => export::export(host, request, &input(request)?),
            "collect" => collect::collect(host, request, &input(request)?),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
