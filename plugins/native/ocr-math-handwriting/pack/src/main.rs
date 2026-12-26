use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<ocr_math_handwriting_pack::Ocr>()
}
