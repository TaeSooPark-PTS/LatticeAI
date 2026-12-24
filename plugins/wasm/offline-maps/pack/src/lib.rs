use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct OfflineMaps;

export_pack!(OfflineMaps);

use offline_maps as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    pins: Vec<(String, f64, f64)>,
    lat: f64,
    lon: f64,
}
impl Pack for OfflineMaps {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "nearest" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { pins, lat, lon } = input(request)?;
        let invalid = || PackError::invalid("invalid offline-maps input");
        let pins = pins
            .into_iter()
            .map(|(address, lat, lon)| lib::Pin {
                address,
                lat,
                lon,
                graph_note: String::new(),
                photo: None,
            })
            .collect::<Vec<_>>();
        Outcome::of(&json!({"result":lib::nearest(&pins,lat,lon).ok_or_else(invalid)?.address}))
    }
}
