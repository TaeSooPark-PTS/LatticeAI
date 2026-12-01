use std::path::PathBuf;

use lattice_host::supervisor::command::{dedup_preserving_order, find_in_path, python_candidates};
use lattice_host::supervisor::{resolve_worker_command, CommandOrigin, ResolveError, StaticProbe};

#[cfg(not(windows))]
const PATH_DIR: &str = "/aaa/bin";
#[cfg(windows)]
const PATH_DIR: &str = r"C:\aaa\bin";
#[cfg(not(windows))]
const PATH_PYTHON: &str = "/aaa/bin/python3";
#[cfg(windows)]
const PATH_PYTHON: &str = r"C:\aaa\bin\python3.exe";
#[cfg(not(windows))]
const ENV_PYTHON: &str = "/zzz/venv/bin/python";
#[cfg(windows)]
const ENV_PYTHON: &str = r"C:\zzz\venv\Scripts\python.exe";
#[cfg(not(windows))]
const SYSTEM_PYTHON: &str = "/usr/bin/python3";
#[cfg(windows)]
const SYSTEM_PYTHON: &str = r"C:\SysPython\python.exe";
#[cfg(windows)]
const SYSTEM_PYTHON_DIR: &str = r"C:\SysPython";

fn probe_with_python_everywhere() -> StaticProbe {
    python_probe()
        .with_env("LTCAI_PYTHON", ENV_PYTHON)
        .with_path_dir(PATH_DIR)
        .with_file(PATH_PYTHON)
        .with_file(ENV_PYTHON)
}

fn python_probe() -> StaticProbe {
    let probe = StaticProbe::new().with_file(SYSTEM_PYTHON);
    #[cfg(windows)]
    let probe = probe.with_path_dir(SYSTEM_PYTHON_DIR);
    probe
}

#[test]
fn python_candidates_keep_declaration_order() {
    let probe = probe_with_python_everywhere();
    let candidates = python_candidates(&probe);
    assert_eq!(candidates[0], ENV_PYTHON);
    assert_eq!(candidates[1], PATH_PYTHON);
    assert!(candidates.iter().any(|c| c == SYSTEM_PYTHON));
    let sorted = {
        let mut copy = candidates.clone();
        copy.sort();
        copy
    };
    assert_ne!(
        candidates, sorted,
        "test fixture must be able to tell sorted from unsorted"
    );
}

#[test]
fn python_candidates_dedup_without_reordering() {
    let probe = StaticProbe::new()
        .with_env("LATTICEAI_WORKER_PYTHON", PATH_PYTHON)
        .with_path_dir(PATH_DIR)
        .with_file(PATH_PYTHON);
    let candidates = python_candidates(&probe);
    assert_eq!(candidates.first().map(String::as_str), Some(PATH_PYTHON));
    assert_eq!(candidates.iter().filter(|c| *c == PATH_PYTHON).count(), 1);
    #[cfg(not(windows))]
    assert_eq!(candidates[1], "/opt/homebrew/bin/python3");
    #[cfg(windows)]
    assert_eq!(candidates, [PATH_PYTHON]);
}

#[test]
fn dedup_preserving_order_is_stable() {
    let input = vec!["c", "a", "c", "b", "a"];
    assert_eq!(dedup_preserving_order(input), vec!["c", "a", "b"]);
}

#[test]
fn rule_one_env_override_wins_over_everything() {
    let probe = probe_with_python_everywhere()
        .with_env("LATTICEAI_DESKTOP_BACKEND_CMD", "/opt/ltcai serve --fast")
        .with_env("LATTICEAI_DESKTOP_BACKEND_CWD", "/opt/work")
        .with_file("/aaa/bin/ltcai")
        .with_importable(ENV_PYTHON);
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.origin, CommandOrigin::EnvOverride);
    assert_eq!(cmd.program, "/opt/ltcai");
    assert_eq!(cmd.args, vec!["serve", "--fast"]);
    assert_eq!(cmd.cwd, Some(PathBuf::from("/opt/work")));
    assert_eq!(cmd.display(), "/opt/ltcai serve --fast");
}

#[test]
fn rule_one_blank_command_falls_through() {
    let probe = StaticProbe::new()
        .with_path_dir(PATH_DIR)
        .with_env("LATTICEAI_DESKTOP_BACKEND_CMD", "   ")
        .with_file(PATH_PYTHON)
        .with_importable(PATH_PYTHON);
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.origin, CommandOrigin::PythonModule);
}

#[test]
fn an_ltcai_on_path_is_no_longer_a_worker() {
    let probe = StaticProbe::new()
        .with_path_dir(PATH_DIR)
        .with_file("/aaa/bin/LTCAI")
        .with_file("/aaa/bin/ltcai");
    assert_eq!(
        resolve_worker_command(&probe, 4899).expect_err("no worker"),
        ResolveError::NotFound,
        "an ltcai on PATH must not be mistaken for a worker — it is this binary"
    );
    let probe = probe.with_file(PATH_PYTHON).with_importable(PATH_PYTHON);
    let cmd = resolve_worker_command(&probe, 4899).expect("resolves");
    assert_eq!(cmd.origin, CommandOrigin::PythonModule);
    assert_eq!(cmd.program, PATH_PYTHON);
}

#[test]
fn rule_two_picks_the_first_importable_candidate_not_the_first_sorted() {
    let probe = probe_with_python_everywhere()
        .with_importable(ENV_PYTHON)
        .with_importable(PATH_PYTHON);
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.origin, CommandOrigin::PythonModule);
    assert_eq!(cmd.program, ENV_PYTHON);
    assert_eq!(
        cmd.display(),
        format!("{ENV_PYTHON} -m uvicorn latticeai.worker_app:create_worker_app --factory --host 127.0.0.1 --port 4825"),
        "the worker profile is served through uvicorn: `python -m latticeai.worker_app` has no __main__ guard and would exit without binding"
    );
}

#[test]
fn rule_two_skips_candidates_that_cannot_import() {
    let probe = probe_with_python_everywhere().with_importable(SYSTEM_PYTHON);
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.program, SYSTEM_PYTHON);
}

#[test]
fn rule_three_uses_the_bundled_tree_with_an_existing_interpreter() {
    let probe = python_probe()
        .with_resource_dir("/App/Contents/Resources")
        .with_file("/App/Contents/Resources/_up_/latticeai/worker_app.py");
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.origin, CommandOrigin::BundledTree);
    assert_eq!(cmd.program, SYSTEM_PYTHON);
    assert_eq!(cmd.cwd, Some(PathBuf::from("/App/Contents/Resources/_up_")));
    assert_eq!(cmd.python_root, cmd.cwd);
}

#[test]
fn rule_three_accepts_resources_root_without_up_dir() {
    let probe = python_probe()
        .with_resource_dir("/App/Contents/Resources")
        .with_file("/App/Contents/Resources/latticeai/worker_app.py");
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.cwd, Some(PathBuf::from("/App/Contents/Resources")));
}

#[test]
fn rule_three_still_accepts_a_pre_v11_6_bundle() {
    let probe = python_probe()
        .with_resource_dir("/App/Contents/Resources")
        .with_file("/App/Contents/Resources/latticeai/cli/entrypoint.py");
    let cmd = resolve_worker_command(&probe, 4825).expect("resolves");
    assert_eq!(cmd.origin, CommandOrigin::BundledTree);
}

#[test]
fn nothing_found_is_an_error_not_a_bogus_command() {
    let err = resolve_worker_command(&StaticProbe::new(), 4825).expect_err("no worker");
    assert_eq!(err, ResolveError::NotFound);
    assert!(err.to_string().contains("latticeai.worker_app"));
}

#[test]
fn command_origin_names_are_stable() {
    assert_eq!(CommandOrigin::EnvOverride.to_string(), "env_override");
    assert_eq!(CommandOrigin::LtcaiOnPath.as_str(), "ltcai_on_path");
    assert_eq!(CommandOrigin::PythonModule.as_str(), "python_module");
    assert_eq!(CommandOrigin::BundledTree.as_str(), "bundled_tree");
}

#[test]
fn find_in_path_uses_platform_search_rules() {
    #[cfg(not(windows))]
    {
        let probe = StaticProbe::new().with_file("/opt/homebrew/bin/ltcai");
        assert_eq!(
            find_in_path(&probe, "ltcai").as_deref(),
            Some("/opt/homebrew/bin/ltcai")
        );
    }
    #[cfg(windows)]
    {
        let probe = StaticProbe::new()
            .with_path_dir(".")
            .with_file(r".\python3.exe")
            .with_path_dir(PATH_DIR)
            .with_file(PATH_PYTHON)
            .with_file("/opt/homebrew/bin/ltcai.exe");
        assert_eq!(
            find_in_path(&probe, "python3").as_deref(),
            Some(PATH_PYTHON)
        );
        assert_eq!(find_in_path(&probe, "ltcai"), None);
    }
}
