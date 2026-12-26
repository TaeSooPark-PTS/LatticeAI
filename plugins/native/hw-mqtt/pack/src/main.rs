use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<hw_mqtt_pack::HwMqtt>()
}
