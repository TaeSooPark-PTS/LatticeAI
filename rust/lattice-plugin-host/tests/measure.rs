//! Prints how long starting takes. Run it with
//! `cargo test --profile dist-small -p lattice-plugin-host --test measure -- --ignored --nocapture`.

mod common;

use std::time::{Duration, Instant};

use common::{component, fixture, host, request, rogue, Application, Checked};

const ROUNDS: usize = 200;

fn show(what: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let at = |permille: usize| times[(times.len() * permille / 1000).min(times.len() - 1)];
    println!(
        "{what}: n={} p50={:?} p95={:?} max={:?}",
        times.len(),
        at(500),
        at(950),
        at(1000)
    );
}

#[test]
#[ignore = "a measurement, not a check"]
fn starting_and_running() -> Checked {
    let manifest = rogue(|_| {})?;
    let component = component(fixture("rogue.wasm"))?;
    let request = request("behave");
    let application = Application::default();
    let time = |rounds: usize, before: &dyn Fn() -> Checked<()>, run: &dyn Fn() -> Checked<()>| {
        (0..rounds)
            .map(|_| {
                before()?;
                let started = Instant::now();
                run()?;
                Ok(started.elapsed())
            })
            .collect::<Checked<Vec<_>>>()
    };
    let folder = tempfile::tempdir()?;
    let host = host(folder.path());
    let compiled = folder.path().join("compiled");
    let invoke = || {
        host.invoke(&manifest, &component, &request, &application)?;
        Ok(())
    };
    let cold = || {
        host.stop();
        if compiled.exists() {
            std::fs::remove_dir_all(&compiled)?;
        }
        Ok(())
    };
    show(
        "new process, compile, first run",
        time(ROUNDS / 10, &cold, &invoke)?,
    );
    let stop = || {
        host.stop();
        Ok(())
    };
    show(
        "new process, compiled before, first run",
        time(ROUNDS, &stop, &invoke)?,
    );
    show(
        "running process, new instance",
        time(ROUNDS * 5, &|| Ok(()), &invoke)?,
    );
    if let Some(process) = host.process_id() {
        let status = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &process.to_string()])
            .output()?;
        let kib = String::from_utf8_lossy(&status.stdout);
        println!("memory of the process: {} KiB", kib.trim());
    }
    Ok(())
}
