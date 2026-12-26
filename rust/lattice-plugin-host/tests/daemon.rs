//! Runs the real process: rogue packs, damaged files, and starting and ending by itself.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::{component, fixture, host, request, rogue, settings, Application, Checked, KEY};
use protocol::bundle::{BundleKind, Draft};
use protocol::client::PluginHost;
use protocol::daemon::Component;
use protocol::signature::{Ed25519Signer, Signer, StaticKeys, TrustedKey};
use protocol::store::{PackStore, Place};
use protocol::types::{Content, ErrorCode, Outcome, PackResult};
use serde_json::json;

fn code(result: PackResult<Outcome>) -> Option<ErrorCode> {
    result.err().map(|error| error.code)
}

struct Rogue {
    host: PluginHost,
    component: Component,
    folder: tempfile::TempDir,
}

impl Rogue {
    fn new() -> Checked<Self> {
        let folder = tempfile::tempdir()?;
        Ok(Self {
            host: host(folder.path()),
            component: component(fixture("rogue.wasm"))?,
            folder,
        })
    }

    fn run(&self, action: &str) -> Checked<PackResult<Outcome>> {
        Ok(self.host.invoke(
            &rogue(|_| {})?,
            &self.component,
            &request(action),
            &Application::default(),
        ))
    }
}

#[cfg(unix)]
fn is_alive(process: u32) -> bool {
    Command::new("kill")
        .args(["-0", &process.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(unix)]
fn wait_until(what: impl Fn() -> bool) -> bool {
    let limit = Instant::now() + Duration::from_secs(20);
    while Instant::now() < limit {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn a_rogue_pack_is_stopped_and_the_process_survives() -> Checked {
    let rogue = Rogue::new()?;
    assert_eq!(rogue.host.process_id(), None);
    assert_eq!(code(rogue.run("behave")?), None);
    let process = rogue.host.process_id();
    assert!(process.is_some());
    for (action, expected) in [
        ("spin", ErrorCode::TimedOut),
        ("grow", ErrorCode::LimitExceeded),
        ("crash", ErrorCode::Internal),
        ("peek", ErrorCode::Internal),
        ("recurse", ErrorCode::Internal),
        ("ask_undeclared", ErrorCode::Denied),
        ("ignore_schema", ErrorCode::Internal),
        ("send_undeclared", ErrorCode::Denied),
        ("flood", ErrorCode::LimitExceeded),
    ] {
        assert_eq!(code(rogue.run(action)?), Some(expected), "{action}");
    }
    for _ in 0..3 {
        assert_eq!(rogue.run("remember")??.output, json!({"ok": true}));
    }
    assert_eq!(rogue.host.process_id(), process);
    Ok(())
}

#[test]
fn large_output_arrives_whole() -> Checked {
    let run = Rogue::new()?;
    let manifest = rogue(|manifest| manifest["limits"]["output_mib"] = json!(8))?;
    let outcome = run.host.invoke(
        &manifest,
        &run.component,
        &request("flood"),
        &Application::default(),
    )?;
    let [file] = outcome.files.as_slice() else {
        return Err("one file expected".into());
    };
    assert!(matches!(&file.content, Content::Inline(bytes) if bytes.0 == vec![0; 2 * 1024 * 1024]));
    Ok(())
}

#[test]
fn questions_go_to_the_application_and_do_not_use_the_packs_time() -> Checked {
    let run = Rogue::new()?;
    let manifest = rogue(|manifest| {
        manifest["capabilities"]["http"] = json!({"hosts": ["example.com"], "methods": ["GET"]})
    })?;
    let application = Application {
        slow: Duration::from_millis(600),
        ..Application::default()
    };
    let result = run.host.invoke(
        &manifest,
        &run.component,
        &request("ask_undeclared"),
        &application,
    );
    assert_eq!(code(result), None);
    assert_eq!(application.asked.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn cancelling_stops_a_pack_that_does_not_listen() -> Checked {
    let run = Rogue::new()?;
    let manifest = rogue(|manifest| manifest["limits"]["timeout_ms"] = json!(60_000))?;
    run.host.prepare(&run.component)?;
    let application = Application::default();
    let started = Instant::now();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            application.cancelled.store(true, Ordering::Release);
        });
        run.host
            .invoke(&manifest, &run.component, &request("spin"), &application)
    });
    assert_eq!(code(result), Some(ErrorCode::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(5));
    Ok(())
}

fn signer() -> Ed25519Signer {
    Ed25519Signer::from_seed(&[1; 32])
}

fn trusted() -> StaticKeys {
    StaticKeys {
        keys: vec![TrustedKey {
            public_key: signer().public_key(),
            publisher: "Tests".into(),
            kinds: vec![BundleKind::Pack],
            revoked: false,
            needs_log: false,
        }],
        ..StaticKeys::default()
    }
}

fn place(folder: &Path) -> Place {
    Place {
        root: folder.join("store"),
        key: KEY,
        target: "x86_64-unknown-linux-gnu".into(),
    }
}

/// From a signed bundle through the store to a result.
#[test]
fn an_installed_pack_runs() -> Checked {
    let folder = tempfile::tempdir()?;
    let source = folder.path().join("source");
    std::fs::create_dir(&source)?;
    std::fs::copy(fixture("rogue.json"), source.join("pack.json"))?;
    std::fs::copy(fixture("rogue.wasm"), source.join("pack.wasm"))?;
    let signer = signer();
    let bundle = folder.path().join("rogue.bundle");
    Draft::pack(&source)?.write(&[&signer], None, std::fs::File::create(&bundle)?)?;
    let keys = trusted();
    let mut store = PackStore::open(place(folder.path()), &keys)?;
    store.install(&bundle, &keys, false)?;
    let pack = store.registry().get("rogue").ok_or("not installed")?;
    let (manifest, component) = (pack.manifest()?, store.component(&pack));
    let host = host(folder.path());
    let run = || {
        host.invoke(
            &manifest,
            &component,
            &request("behave"),
            &Application::default(),
        )
    };
    assert_eq!(code(run()), None);
    host.stop();
    std::fs::copy(fixture("rogue.json"), &component.path)?;
    std::fs::remove_dir_all(folder.path().join("compiled"))?;
    assert_eq!(code(run()), Some(ErrorCode::Denied));
    Ok(())
}

/// A pack file made when protocol 3.0 was current, as it lies on the disk of its publisher.
#[test]
fn a_pack_released_for_protocol_3_0_installs_and_runs() -> Checked {
    let folder = tempfile::tempdir()?;
    let released =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/compat/pack-3.0.latticepack");
    let mut store = PackStore::open(place(folder.path()), &trusted())?;
    store.install(&released, &trusted(), false)?;
    let pack = store.registry().get("rogue").ok_or("not installed")?;
    let result = host(folder.path()).invoke(
        &pack.manifest()?,
        &store.component(&pack),
        &request("behave"),
        &Application::default(),
    );
    assert_eq!(code(result), None);
    Ok(())
}

#[test]
fn a_component_that_is_not_the_installed_one_never_runs() -> Checked {
    let mut run = Rogue::new()?;
    let mut bytes = std::fs::read(fixture("rogue.wasm"))?;
    if let Some(byte) = bytes.last_mut() {
        *byte ^= 1;
    }
    run.component.path = run.folder.path().join("changed.wasm");
    std::fs::write(&run.component.path, bytes)?;
    assert_eq!(code(run.run("behave")?), Some(ErrorCode::Denied));
    #[cfg(unix)]
    {
        run.component.path = run.folder.path().join("link.wasm");
        std::os::unix::fs::symlink(fixture("rogue.wasm"), &run.component.path)?;
        assert_eq!(code(run.run("behave")?), Some(ErrorCode::Unavailable));
    }
    Ok(())
}

/// Imports of other worlds, a core module, and a component without the export.
#[test]
fn components_that_want_more_than_the_contract_never_run() -> Checked {
    let folder = tempfile::tempdir()?;
    let host = host(folder.path());
    for (name, text) in [
        (
            "files",
            r#"(component (import "wasi:filesystem/preopens@0.2.0" (instance)))"#,
        ),
        (
            "sockets",
            r#"(component (import "wasi:sockets/tcp@0.2.0" (instance)))"#,
        ),
        (
            "environment",
            r#"(component (import "wasi:cli/environment@0.2.0" (instance)))"#,
        ),
        (
            "clock",
            r#"(component (import "wasi:clocks/wall-clock@0.2.0" (instance)))"#,
        ),
        (
            "function",
            r#"(component (import "open" (func (param "path" string))))"#,
        ),
        (
            "other version",
            r#"(component (import "lattice:plugin/host@9.0.0" (instance)))"#,
        ),
        ("empty", "(component)"),
        ("module", "(module)"),
    ] {
        let path = folder.path().join("built.wasm");
        std::fs::write(&path, wat::parse_str(text)?)?;
        let result = host.prepare(&component(path)?);
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::Unsupported),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn a_changed_compiled_component_is_thrown_away() -> Checked {
    let run = Rogue::new()?;
    run.host.prepare(&run.component)?;
    let compiled = run.folder.path().join("compiled");
    let only = || -> Checked<std::path::PathBuf> {
        let mut files = std::fs::read_dir(&compiled)?;
        let file = files.next().ok_or("nothing was kept")??.path();
        assert!(files.next().is_none());
        Ok(file)
    };
    let file = only()?;
    let good = std::fs::read(&file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file)?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&compiled)?.permissions().mode() & 0o777,
            0o700
        );
    }
    for change in [0, good.len() / 2, good.len() - 1] {
        run.host.stop();
        let mut bad = good.clone();
        bad[change] ^= 0x40;
        std::fs::write(&file, &bad)?;
        assert_eq!(code(run.run("behave")?), None, "byte {change}");
        assert_ne!(std::fs::read(only()?)?, bad, "byte {change}");
    }
    run.host.stop();
    std::fs::write(&file, &good[..10])?;
    assert_eq!(code(run.run("behave")?), None);
    assert!(std::fs::read(only()?)?.len() > 10);
    Ok(())
}

#[test]
fn a_compiled_component_of_another_installation_is_not_used() -> Checked {
    let run = Rogue::new()?;
    run.host.prepare(&run.component)?;
    run.host.stop();
    let mut other = settings(run.folder.path());
    other.cache_key = KEY.map(|byte| byte + 1);
    let gone = Component {
        path: run.folder.path().join("missing.wasm"),
        ..run.component.clone()
    };
    assert!(PluginHost::new(other).prepare(&gone).is_err());
    Ok(())
}

#[test]
fn many_runs_share_the_places_and_all_finish() -> Checked {
    let run = Rogue::new()?;
    let codes = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..24)
            .map(|index| {
                let action = if index % 6 == 0 { "spin" } else { "behave" };
                let run = &run;
                scope.spawn(move || run.run(action).map(code).map_err(|error| error.to_string()))
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().unwrap_or_else(|_| Err("panicked".into())))
            .collect::<Vec<_>>()
    });
    for (index, result) in codes.into_iter().enumerate() {
        let expected = (index % 6 == 0).then_some(ErrorCode::TimedOut);
        assert_eq!(result?, expected, "{index}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn the_process_ends_when_idle_and_starts_again() -> Checked {
    let mut run = Rogue::new()?;
    let mut short = settings(run.folder.path());
    short.component_idle = Duration::from_millis(100);
    short.process_idle = Duration::from_millis(400);
    run.host = PluginHost::new(short);
    assert_eq!(code(run.run("behave")?), None);
    let first = run.host.process_id().ok_or("no process")?;
    assert!(wait_until(
        || run.host.process_id().is_none() && !is_alive(first)
    ));
    assert_eq!(code(run.run("behave")?), None);
    assert_ne!(run.host.process_id(), Some(first));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_killed_process_fails_its_runs_and_is_replaced() -> Checked {
    let run = Rogue::new()?;
    let manifest = rogue(|manifest| manifest["limits"]["timeout_ms"] = json!(60_000))?;
    run.host.prepare(&run.component)?;
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            run.host.stop();
        });
        run.host.invoke(
            &manifest,
            &run.component,
            &request("spin"),
            &Application::default(),
        )
    });
    assert_eq!(code(result), Some(ErrorCode::Unavailable));
    assert_eq!(code(run.run("behave")?), None);
    let process = run.host.process_id().ok_or("no process")?;
    drop(run);
    assert!(wait_until(|| !is_alive(process)));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn the_process_gets_no_environment_and_no_new_rights() -> Checked {
    let run = Rogue::new()?;
    assert_eq!(code(run.run("behave")?), None);
    let process = run.host.process_id().ok_or("no process")?;
    let folder = std::path::Path::new("/proc").join(process.to_string());
    let status = std::fs::read_to_string(folder.join("status"))?;
    assert!(status.contains("NoNewPrivs:\t1"));
    let environment = std::fs::read(folder.join("environ")).unwrap_or_default();
    assert_eq!(environment, b"");
    let command = std::fs::read(folder.join("cmdline"))?;
    assert_eq!(
        command
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .count(),
        1
    );
    Ok(())
}

#[test]
fn unreadable_orders_end_the_process() -> Checked {
    for order in [
        &b"\0\0\0\x02{}"[..],
        b"\xff\xff\xff\xff",
        b"GET / HTTP/1.1\r\n\r\n",
        b"",
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lattice-pluginhostd"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut input) = child.stdin.take() {
            input.write_all(order)?;
        }
        let output = child.wait_with_output()?;
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    Ok(())
}
