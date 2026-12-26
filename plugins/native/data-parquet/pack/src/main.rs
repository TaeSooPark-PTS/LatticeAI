use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<data_parquet_pack::DataParquet>()
}
