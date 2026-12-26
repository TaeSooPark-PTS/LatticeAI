//! Prints how long reading the registry takes at start. Run it with
//! `cargo test --release -p lattice-plugin-api --test bundles -- --ignored --nocapture`.

use std::hint::black_box;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use crate::common::{manifest, Checked, KEY};
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::manifest::Manifest;
use lattice_plugin_api::registry::{compile, Installed, Registry};
use serde_json::json;

const ROUNDS: usize = 1_000;

/// Asks the system to drop its copy of a file, so that the next read comes from the disk.
fn forget(path: &Path) -> Checked {
    let status = Command::new("dd")
        .arg(format!("of={}", path.display()))
        .args([
            "oflag=nocache",
            "conv=notrunc,fdatasync",
            "count=0",
            "status=none",
        ])
        .stdin(Stdio::null())
        .status()?;
    status.success().then_some(()).ok_or("dd failed")?;
    Ok(())
}

fn open_all(path: &Path, rounds: usize, before: impl Fn() -> Checked) -> Checked<String> {
    let mut times = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        before()?;
        let started = Instant::now();
        let registry = Registry::open(path, &KEY)?;
        for pack in registry.iter() {
            black_box((
                pack.id(),
                pack.name(true),
                pack.approval(),
                pack.capabilities(),
            ));
        }
        times.push(started.elapsed());
    }
    times.sort_unstable();
    Ok(format!(
        "n={rounds} p50={:?} p95={:?} max={:?}",
        times[rounds / 2],
        times[rounds * 95 / 100],
        times[rounds - 1]
    ))
}

/// A manifest of a realistic size: six actions with described fields.
fn installed(number: usize) -> Checked<Installed> {
    let id = format!("pack-{number}");
    let mut json = manifest(&id, "1.0.0");
    let fields: serde_json::Map<_, _> = (0..12)
        .map(|field| {
            (
                format!("field_{field}"),
                json!({"type": "string", "maxLength": 200, "description": "One described field."}),
            )
        })
        .collect();
    let mut action = json["actions"][0].clone();
    action["input"]["properties"] = fields.into();
    json["actions"] = (0..6)
        .map(|number| {
            let mut action = action.clone();
            action["name"] = format!("action_{number}").into();
            action
        })
        .collect::<Vec<_>>()
        .into();
    let manifest_json = json.to_string();
    Ok(Installed {
        manifest: Manifest::parse(manifest_json.as_bytes()).map_err(|error| error.message)?,
        manifest_json,
        digest: Checksum::of(id.as_bytes()),
        entry: "pack.wasm".into(),
        entry_sha256: Checksum::of(b"program"),
        publisher: "Tests".into(),
    })
}

#[test]
#[ignore = "a measurement, not a check"]
fn reading_the_registry_at_start() -> Checked {
    let folder = tempfile::tempdir()?;
    for count in [61, 180] {
        let packs = (0..count).map(installed).collect::<Checked<Vec<_>>>()?;
        let path = folder.path().join("pack-registry.bin");
        std::fs::write(&path, compile(&packs, &KEY)?)?;
        let cached = open_all(&path, ROUNDS, || Ok(()))?;
        let from_disk = if cfg!(target_os = "linux") {
            open_all(&path, ROUNDS / 5, || forget(&path))?
        } else {
            "not measured here".into()
        };
        let started = Instant::now();
        for pack in &packs {
            black_box(
                Manifest::parse(pack.manifest_json.as_bytes()).map_err(|error| error.message)?,
            );
        }
        println!(
            "{count} packs, {} KiB\n  cached: {cached}\n  dropped from the cache: {from_disk}\n  parsing every manifest instead: {:?}",
            std::fs::metadata(&path)?.len() / 1024,
            started.elapsed()
        );
    }
    Ok(())
}
