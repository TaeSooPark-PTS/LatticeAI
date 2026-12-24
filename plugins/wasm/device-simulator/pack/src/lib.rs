use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct DeviceSimulator;

export_pack!(DeviceSimulator);

use device_simulator as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    bytes: Vec<u8>,
}
impl Pack for DeviceSimulator {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "uart" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { bytes } = input(request)?;
        let invalid = || PackError::invalid("invalid device-simulator input");
        Outcome::of(
            &json!({"result":lib::Device::default().uart_lines(&bytes,lib::Fault::None).map_err(|_|invalid())?}),
        )
    }
}
