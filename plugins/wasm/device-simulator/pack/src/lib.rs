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
        if request.action == "scenario" {
            #[derive(Deserialize)]
            struct Step {
                protocol: String,
                bytes: Vec<u8>,
                fault: Option<String>,
                flip: Option<usize>,
            }
            #[derive(Deserialize)]
            struct Run {
                steps: Vec<serde_json::Value>,
            }
            let mut device = lib::Device::default();
            let mut responses = vec![];
            let mut warnings = vec![];
            for (index, v) in input::<Run>(request)?.steps.into_iter().enumerate() {
                let run = || -> Result<Vec<u8>, lib::Error> {
                    let step: Step =
                        serde_json::from_value(v).map_err(|_| lib::Error::Malformed)?;
                    let protocol = match step.protocol.as_str() {
                        "mqtt" => lib::Protocol::Mqtt,
                        "modbus" => lib::Protocol::ModbusPdu,
                        "uart" => lib::Protocol::Uart,
                        _ => return Err(lib::Error::Malformed),
                    };
                    let fault = match step.fault.as_deref() {
                        None => lib::Fault::None,
                        Some("timeout") => lib::Fault::Timeout,
                        Some("disconnect") => lib::Fault::Disconnect,
                        Some("flip") => lib::Fault::Flip(step.flip.ok_or(lib::Error::Malformed)?),
                        _ => return Err(lib::Error::Malformed),
                    };
                    device.exchange(protocol, step.bytes, fault)
                };
                match run() {
                    Ok(data) => responses.push(data),
                    Err(e) => warnings.push(json!({"index":index,"reason":format!("{e:?}")})),
                }
            }
            if responses.is_empty() {
                return Err(PackError::invalid("no successful exchanges"));
            }
            return Outcome::of(&json!({"result":responses,"warnings":warnings}));
        }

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
