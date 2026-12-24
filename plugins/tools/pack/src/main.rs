use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use lattice_pack_tool::{build, check, create, workspace, Result};
use protocol::manifest::PackKind;

const USAGE: &str = "\
cargo pack check [ID...]              build packs and run their cases; all packs without an ID
cargo pack build [--target T] [ID...] write packs to dist/, ready for signing
cargo pack new wasm|native ID         create a pack
cargo pack list                       show all packs
";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn say(line: &str) -> Result<()> {
    writeln!(std::io::stdout(), "{line}").map_err(|error| error.to_string())
}

fn run(arguments: &[String]) -> Result<()> {
    let root = workspace::find_root(&std::env::current_dir().map_err(|error| error.to_string())?)?;
    let (command, rest) = arguments.split_first().ok_or(USAGE)?;
    match (command.as_str(), rest) {
        ("list", []) => {
            for pack in workspace::packs(&root)? {
                say(&format!(
                    "{:<8}{:<28}{}",
                    match pack.manifest.kind {
                        PackKind::Wasm => "wasm",
                        PackKind::Native => "native",
                    },
                    pack.manifest.id,
                    pack.manifest.name.en
                ))?;
            }
            Ok(())
        }
        ("check", ids) => {
            let mut failed = Vec::new();
            for pack in workspace::select(&root, ids)? {
                match check::check(&root, &pack) {
                    Ok(cases) => say(&format!("ok      {} ({cases} cases)", pack.manifest.id))?,
                    Err(problems) => {
                        failed.push(pack.manifest.id.clone());
                        for problem in problems {
                            say(&format!("FAILED  {}: {problem}", pack.manifest.id))?;
                        }
                    }
                }
            }
            if failed.is_empty() {
                Ok(())
            } else {
                Err(format!("{} failed", failed.join(", ")))
            }
        }
        ("build", [flag, target, ids @ ..]) if flag == "--target" => {
            build_all(&root, Some(target), ids)
        }
        ("build", ids) => build_all(&root, None, ids),
        ("new", [kind, id]) => {
            let kind = match kind.as_str() {
                "wasm" => PackKind::Wasm,
                "native" => PackKind::Native,
                _ => return Err(USAGE.into()),
            };
            let folder: PathBuf = create::create(&root, kind, id)?;
            say(&format!("created {}", folder.display()))
        }
        _ => Err(USAGE.into()),
    }
}

fn build_all(root: &std::path::Path, target: Option<&str>, ids: &[String]) -> Result<()> {
    for pack in workspace::select(root, ids)? {
        let folder = build::stage(root, &pack, target)?;
        say(&folder.display().to_string())?;
    }
    Ok(())
}
