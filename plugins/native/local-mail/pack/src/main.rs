use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<local_mail_pack::LocalMail>()
}
