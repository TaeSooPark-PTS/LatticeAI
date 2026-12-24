//! Builds packs for real and runs them, well-behaved ones and one that breaks every rule.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_tool::build::{entry, stage};
use lattice_pack_tool::check::{check, Built, WorkFolder};
use lattice_pack_tool::run::WasmPack;
use lattice_pack_tool::workspace::{load, packs, Pack};
use protocol::manifest::PackKind;
use protocol::types::{ErrorCode, Outcome, PackResult};
use serde_json::json;

type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rogue() -> &'static Result<(Pack, Built), String> {
    static ROGUE: OnceLock<Result<(Pack, Built), String>> = OnceLock::new();
    ROGUE.get_or_init(|| {
        let pack = load(&root().join("tools/rogue/pack"), PackKind::Wasm)?;
        let built = Built::new(&root(), &pack)?;
        Ok((pack, built))
    })
}

fn misbehave(action: &str) -> Checked<PackResult<Outcome>> {
    let (pack, built) = rogue().as_ref().map_err(String::as_str)?;
    let host = Arc::new(MemoryHost::new(pack.manifest.clone()));
    let work = WorkFolder::new()?;
    Ok(built.run(&host, &host.request(action, json!({})), &work.0))
}

fn code(action: &str) -> Checked<Option<ErrorCode>> {
    Ok(misbehave(action)?.err().map(|error| error.code))
}

#[test]
fn every_pack_in_the_workspace_passes_its_cases() -> Checked {
    let all = packs(&root())?;
    assert!(all.len() >= 2);
    for pack in all.iter().filter(|pack| pack.manifest.example) {
        assert_eq!(check(&root(), pack).err(), None, "{}", pack.manifest.id);
    }
    Ok(())
}

#[test]
fn a_rogue_pack_is_stopped_and_the_host_stays_usable() -> Checked {
    assert_eq!(code("behave")?, None);
    let started = Instant::now();
    assert_eq!(code("spin")?, Some(ErrorCode::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(code("grow")?, Some(ErrorCode::LimitExceeded));
    assert_eq!(code("crash")?, Some(ErrorCode::Internal));
    assert_eq!(code("peek")?, Some(ErrorCode::Internal));
    assert_eq!(code("recurse")?, Some(ErrorCode::Internal));
    assert_eq!(code("behave")?, None);
    Ok(())
}

#[test]
fn what_the_manifest_does_not_name_is_refused() -> Checked {
    assert_eq!(code("ask_undeclared")?, Some(ErrorCode::Denied));
    for action in ["ignore_schema", "send_undeclared", "flood"] {
        assert!(misbehave(action)?.is_err(), "{action}");
    }
    Ok(())
}

#[test]
fn nothing_stays_in_memory_between_calls() -> Checked {
    for _ in 0..2 {
        assert_eq!(misbehave("remember")??.output, json!({"ok": true}));
    }
    Ok(())
}

#[test]
fn cancelling_stops_a_pack_that_does_not_listen() -> Checked {
    let (pack, built) = rogue().as_ref().map_err(String::as_str)?;
    let mut manifest = pack.manifest.clone();
    manifest.limits.timeout_ms = 30_000;
    let host = Arc::new(MemoryHost::new(manifest));
    host.cancel();
    let work = WorkFolder::new()?;
    let started = Instant::now();
    let result = built.run(&host, &host.request("spin", json!({})), &work.0);
    assert_eq!(
        result.err().map(|error| error.code),
        Some(ErrorCode::Cancelled)
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    Ok(())
}

#[test]
fn a_plain_module_is_not_a_pack() {
    assert!(WasmPack::load(b"\0asm\x01\0\0\0").is_err());
    assert!(WasmPack::load(b"not wasm").is_err());
}

#[test]
fn builds_are_the_same_every_time_and_hold_no_local_paths() -> Checked {
    let pack = load(&root().join("tools/rogue/pack"), PackKind::Wasm)?;
    let bytes = entry(&root(), &pack, None)?;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
    assert!(!bytes
        .windows(home.len())
        .any(|part| part == home.as_bytes()));
    assert_eq!(bytes, entry(&root(), &pack, None)?);
    let folder = stage(&root(), &pack, None)?;
    assert_eq!(std::fs::read(folder.join("pack.wasm"))?, bytes);
    std::fs::remove_dir_all(folder)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_native_program_that_does_not_speak_the_protocol_fails() -> Checked {
    let pack = load(
        &root().join("native/example-checksum/pack"),
        PackKind::Native,
    )?;
    for program in ["/bin/true", "/bin/cat", "/usr/bin/yes"] {
        let host = Arc::new(MemoryHost::new(pack.manifest.clone()).file(
            "files",
            "a.txt",
            "text/plain",
            b"a",
        ));
        let work = WorkFolder::new()?;
        let result =
            Built::Native(program.into()).run(&host, &host.request("sum", json!({})), &work.0);
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::Internal),
            "{program}"
        );
    }
    Ok(())
}
