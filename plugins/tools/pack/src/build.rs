//! Compiles packs.

use std::path::{Path, PathBuf};
use std::process::Command;

use protocol::manifest::PackKind;
use wit_component::ComponentEncoder;

use crate::workspace::{crate_name, Pack};
use crate::Result;

const WASM_TARGET: &str = "wasm32-unknown-unknown";
const NO_RANDOM: &str = "--cfg=getrandom_backend=\"unsupported\"";

/// Native packs that need a newer macOS than the app, with the oldest release they run on.
const NEWER_MACOS: &[(&str, &str)] = &[("smt-z3", "13.3")];

/// Builds a pack and returns its entry: the component, or the program for `target`.
pub fn entry(root: &Path, pack: &Pack, target: Option<&str>) -> Result<Vec<u8>> {
    let path = compile(root, pack, target)?;
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    match pack.manifest.kind {
        PackKind::Wasm => component(&bytes),
        PackKind::Native => Ok(bytes),
    }
}

/// Wraps the compiled module as a component. It gets no WASI, so no clock, files or sockets.
fn component(module: &[u8]) -> Result<Vec<u8>> {
    ComponentEncoder::default()
        .validate(true)
        .module(module)
        .and_then(|encoder| encoder.encode())
        .map_err(|error| format!("cannot make a component: {error:#}"))
}

/// Builds a pack with cargo and returns the path of what cargo wrote.
pub fn compile(root: &Path, pack: &Pack, target: Option<&str>) -> Result<PathBuf> {
    let id = &pack.manifest.id;
    let name = crate_name(id);
    let host;
    let (target, profile, folder, file) = match pack.manifest.kind {
        PackKind::Wasm => {
            if target.is_some_and(|target| target != WASM_TARGET) {
                return Err(format!("{id} is a WASM pack and has no other target"));
            }
            let file = format!("{}.wasm", name.replace('-', "_"));
            (WASM_TARGET, "wasm", "wasm", file)
        }
        PackKind::Native => {
            let target = match target {
                Some(target) => target,
                None => {
                    host = host_target()?;
                    &host
                }
            };
            let suffix = if target.contains("windows") {
                ".exe"
            } else {
                ""
            };
            (target, "release", "release", format!("{name}{suffix}"))
        }
    };
    let mut command = Command::new(cargo());
    command
        .current_dir(root)
        .args(["build", "--quiet", "--locked", "--package", &name])
        .args(["--target", target, "--profile", profile])
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            rust_flags(root, pack.manifest.kind),
        );
    if let Some(oldest) = newer_macos(id, target) {
        command.env("MACOSX_DEPLOYMENT_TARGET", oldest);
    }
    let status = command
        .status()
        .map_err(|error| format!("cannot run cargo: {error}"))?;
    if !status.success() {
        return Err(format!("{id} does not compile"));
    }
    let output = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root.join("target"), |folder| root.join(folder));
    Ok(output.join(target).join(folder).join(file))
}

/// The macOS release a pack is built for when it cannot run on the oldest one the app supports.
fn newer_macos(id: &str, target: &str) -> Option<&'static str> {
    if !target.ends_with("-apple-darwin") {
        return None;
    }
    NEWER_MACOS
        .iter()
        .find_map(|(pack, oldest)| (*pack == id).then_some(*oldest))
}

/// Keeps the paths of this computer out of the result, so every computer builds the same bytes. A component has no source of
/// random numbers, so a library that asks for one is told so instead of being given a weak one.
fn rust_flags(root: &Path, kind: PackKind) -> String {
    let registry = std::env::var_os("CARGO_HOME").map_or_else(
        || {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".cargo"))
        },
        |home| Some(PathBuf::from(home)),
    );
    [
        Some((root.to_path_buf(), "/pack")),
        registry.map(|folder| (folder, "/cargo")),
    ]
    .into_iter()
    .flatten()
    .map(|(folder, name)| format!("--remap-path-prefix={}={name}", folder.display()))
    .chain((kind == PackKind::Wasm).then(|| NO_RANDOM.into()))
    .collect::<Vec<_>>()
    .join("\u{1f}")
}

fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

fn host_target() -> Result<String> {
    let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("-vV")
        .output()
        .map_err(|error| format!("cannot run rustc: {error}"))?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_string)
        .ok_or_else(|| "rustc does not name its host".into())
}

/// Writes `dist/<id>-<version>/` with the manifest, the entry and the screen, if there is one. Several targets of a native
/// pack share one folder.
pub fn stage(root: &Path, pack: &Pack, target: Option<&str>) -> Result<PathBuf> {
    let host;
    let target = match (pack.manifest.kind, target) {
        (PackKind::Native, None) => {
            host = host_target()?;
            Some(host.as_str())
        }
        (_, target) => target,
    };
    let bytes = entry(root, pack, target)?;
    let folder = root
        .join("dist")
        .join(format!("{}-{}", pack.manifest.id, pack.manifest.version));
    let path = folder.join(pack.manifest.entry(target.unwrap_or(WASM_TARGET)));
    let parent = path.parent().unwrap_or(&folder);
    std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    std::fs::write(&path, bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    make_executable(&path, pack.manifest.kind)?;
    let manifest = folder.join("pack.json");
    std::fs::copy(pack.folder.join("pack.json"), &manifest)
        .map_err(|error| format!("{}: {error}", manifest.display()))?;
    let screen = folder.join("ui");
    if screen.is_dir() {
        std::fs::remove_dir_all(&screen)
            .map_err(|error| format!("{}: {error}", screen.display()))?;
    }
    if pack.folder.join("ui").is_dir() {
        copy_screen(&pack.folder.join("ui"), &screen)?;
    }
    Ok(folder)
}

/// Copies the screen of a pack. A link would carry something from outside, so it is refused.
fn copy_screen(from: &Path, to: &Path) -> Result<()> {
    let told = |error: std::io::Error| format!("{}: {error}", from.display());
    std::fs::create_dir_all(to).map_err(told)?;
    for entry in std::fs::read_dir(from).map_err(told)? {
        let entry = entry.map_err(told)?;
        let kind = entry.file_type().map_err(told)?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_screen(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target).map_err(told)?;
        } else {
            return Err(format!("{} is a link", entry.path().display()));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path, kind: PackKind) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = match kind {
        PackKind::Wasm => 0o644,
        PackKind::Native => 0o755,
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path, _kind: PackKind) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::newer_macos;

    #[test]
    fn only_a_pack_that_needs_it_is_built_for_a_newer_macos() {
        assert_eq!(newer_macos("smt-z3", "aarch64-apple-darwin"), Some("13.3"));
        assert_eq!(newer_macos("smt-z3", "x86_64-pc-windows-msvc"), None);
        assert_eq!(newer_macos("data-duckdb", "aarch64-apple-darwin"), None);
    }
}
