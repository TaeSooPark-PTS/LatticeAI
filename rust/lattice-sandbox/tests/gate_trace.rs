use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use lattice_harness_api::code::{GateKind, Severity, StackTraceExtractor, StaticGate};
use lattice_harness_api::ids::{RunId, ToolCallId};
use lattice_harness_api::tool::OutputSpool;
use lattice_sandbox::{FileSpool, SandboxConfig, StackTraceParser, TreeSitterGate};

fn gate(data: &std::path::Path, tools: Vec<std::path::PathBuf>) -> TreeSitterGate {
    TreeSitterGate::new(SandboxConfig::new(data).with_tool_dirs(tools))
}

#[tokio::test]
async fn valid_sources_pass_the_syntax_gate_and_missing_linters_are_skipped() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    fs::write(work.path().join("ok.py"), "def f(x):\n    return x + 1\n").expect("write");
    fs::write(work.path().join("ok.rs"), "fn main() { let _x = 1; }\n").expect("write");
    let report = gate(data.path(), Vec::new())
        .check(
            &work.path().to_string_lossy(),
            vec!["ok.py".to_string(), "ok.rs".to_string()],
        )
        .await
        .expect("check");
    assert!(report.passed, "{report:?}");
    assert_eq!(report.gates_run, vec![GateKind::Syntax]);
    assert!(report
        .skipped
        .iter()
        .any(|s| s == "ruff (lint): not installed"));
    assert!(report
        .skipped
        .iter()
        .any(|s| s == "mypy (type check): not installed"));
}

#[tokio::test]
async fn syntax_errors_fail_the_gate_with_locations() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    fs::write(
        work.path().join("bad.rs"),
        "fn main() {\n    let x = ;\n}\n",
    )
    .expect("write");
    fs::write(work.path().join("bad.json"), "{\"a\": }").expect("write");
    let report = gate(data.path(), Vec::new())
        .check(
            &work.path().to_string_lossy(),
            vec!["bad.rs".to_string(), "bad.json".to_string()],
        )
        .await
        .expect("check");
    assert!(!report.passed);
    let rust = report
        .diagnostics
        .iter()
        .find(|d| d.file == "bad.rs")
        .expect("rust diagnostic");
    assert_eq!(rust.severity, Severity::Error);
    assert_eq!(rust.line, 2);
    assert!(report.diagnostics.iter().any(|d| d.file == "bad.json"));
}

#[tokio::test]
async fn a_gate_with_no_syntax_run_does_not_pass() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    fs::write(work.path().join("README.md"), "# hi\n").expect("write");
    let report = gate(data.path(), Vec::new())
        .check(
            &work.path().to_string_lossy(),
            vec!["README.md".to_string()],
        )
        .await
        .expect("check");
    assert!(!report.passed);
    assert!(report.gates_run.is_empty());
    assert!(report
        .skipped
        .iter()
        .any(|s| s.contains("no grammar for README.md")));
}

#[tokio::test]
async fn installed_linters_run_and_their_findings_are_parsed() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    let tools = tempfile::tempdir().expect("tools");
    #[cfg(unix)]
    {
        let ruff = tools.path().join("ruff");
        fs::write(
            &ruff,
            "#!/bin/sh\necho 'ok.py:1:8: F401 [*] os imported but unused'\necho 'ok.py:2:1: E501 Line too long'\nexit 1\n",
        )
        .expect("write");
        fs::set_permissions(&ruff, fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    #[cfg(windows)]
    {
        let source = tools.path().join("fixture.rs");
        fs::write(
            &source,
            r#"fn main() {
            println!("ok.py:1:8: F401 [*] os imported but unused");
            println!("ok.py:2:1: E501 Line too long");
            std::process::exit(1);
        }"#,
        )
        .expect("write");
        let compiled = std::process::Command::new("rustc.exe")
            .arg(source)
            .arg("-o")
            .arg(tools.path().join("ruff.exe"))
            .status()
            .expect("rustc");
        assert!(compiled.success());
    }
    fs::write(work.path().join("ok.py"), "import os\nx = 1\n").expect("write");
    let report = gate(data.path(), vec![tools.path().to_path_buf()])
        .check(&work.path().to_string_lossy(), vec!["ok.py".to_string()])
        .await
        .expect("check");
    assert!(report.gates_run.contains(&GateKind::Lint), "{report:?}");
    let f401 = report
        .diagnostics
        .iter()
        .find(|d| d.code == "F401")
        .expect("F401");
    assert_eq!(
        (f401.line, f401.column, f401.severity),
        (1, 8, Severity::Error)
    );
    assert!(report
        .diagnostics
        .iter()
        .any(|d| d.code == "E501" && d.severity == Severity::Warning));
    assert!(!report.passed);
}

#[tokio::test]
async fn gate_paths_cannot_escape_the_root() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    let result = gate(data.path(), Vec::new())
        .check(&work.path().to_string_lossy(), vec!["../x.py".to_string()])
        .await;
    assert!(matches!(
        result,
        Err(lattice_harness_api::HarnessError::PolicyDenied { .. })
    ));
}

#[test]
fn python_traceback_is_parsed_innermost_first() {
    let stderr = "Traceback (most recent call last):\n  File \"/ws/app/main.py\", line 10, in <module>\n    run()\n  File \"/ws/app/main.py\", line 6, in run\n    helper()\n  File \"/usr/lib/python3.12/site-packages/lib/x.py\", line 3, in helper\n    raise ValueError('bad value')\nValueError: bad value\n";
    let failure = StackTraceParser.extract(stderr, "/ws").expect("python");
    assert_eq!(failure.language, "python");
    assert_eq!(failure.error_type, "ValueError");
    assert_eq!(failure.message, "bad value");
    assert_eq!(failure.frames.len(), 3);
    assert_eq!(failure.frames[0].function, "helper");
    assert!(!failure.frames[0].in_workspace);
    assert_eq!(failure.frames[2].line, 10);
    assert!(failure.frames[2].in_workspace);
}

#[test]
fn node_stack_is_parsed() {
    let stderr = "/ws/src/index.js:4\n  throw new TypeError('nope');\n  ^\n\nTypeError: nope\n    at boom (/ws/src/index.js:4:9)\n    at Object.<anonymous> (file:///ws/src/main.mjs:7:1)\n    at Module._compile (node:internal/modules/cjs/loader:1256:14)\n    at /ws/node_modules/dep/index.js:2:3\n";
    let failure = StackTraceParser.extract(stderr, "/ws").expect("node");
    assert_eq!(failure.language, "javascript");
    assert_eq!(failure.error_type, "TypeError");
    assert_eq!(failure.message, "nope");
    let frames: Vec<(&str, u32, bool)> = failure
        .frames
        .iter()
        .map(|f| (f.file.as_str(), f.line, f.in_workspace))
        .collect();
    assert_eq!(
        frames,
        vec![
            ("/ws/src/index.js", 4, true),
            ("/ws/src/main.mjs", 7, true),
            ("node:internal/modules/cjs/loader", 1256, false),
            ("/ws/node_modules/dep/index.js", 2, false),
        ]
    );
}

#[test]
fn rust_panic_and_backtrace_are_parsed() {
    let stderr = "thread 'main' panicked at src/main.rs:5:9:\nindex out of bounds\nstack backtrace:\n   0: std::panicking::begin_panic\n             at /rustc/abc/library/std/src/panicking.rs:600:5\n   1: demo::compute\n             at ./src/lib.rs:12:5\n   2: demo::main\n             at ./src/main.rs:5:9\n";
    let failure = StackTraceParser.extract(stderr, "/ws").expect("rust");
    assert_eq!(failure.language, "rust");
    assert_eq!(failure.error_type, "panic");
    assert_eq!(failure.message, "index out of bounds");
    assert_eq!(failure.frames[0].file, "src/main.rs");
    assert!(failure.frames[0].in_workspace);
    assert!(!failure.frames[1].in_workspace);
    assert_eq!(failure.frames[2].function, "demo::compute");
    assert!(failure.frames[2].in_workspace);
}

#[test]
fn legacy_rust_panic_and_compile_errors_are_parsed() {
    let legacy = "thread 'main' panicked at 'boom', src/lib.rs:3:5\n";
    let failure = StackTraceParser.extract(legacy, "/ws").expect("legacy");
    assert_eq!(failure.message, "boom");
    assert_eq!(failure.frames[0].line, 3);
    let compile =
        "error[E0425]: cannot find value \u{60}y\u{60} in this scope\n --> src/main.rs:2:13\n  |\n";
    let failure = StackTraceParser.extract(compile, "/ws").expect("compile");
    assert_eq!(failure.error_type, "E0425");
    assert_eq!(failure.frames[0].file, "src/main.rs");
    assert!(failure.frames[0].in_workspace);
    assert!(StackTraceParser.extract("all good\n", "/ws").is_none());
}

#[tokio::test]
async fn spool_files_are_private_and_hashed() {
    let data = tempfile::tempdir().expect("data");
    let spool = FileSpool::new(&SandboxConfig::new(data.path()));
    let handle = spool
        .persist(
            &RunId::new("run-7"),
            &ToolCallId::new("call-1"),
            "hello spool",
        )
        .await
        .expect("persist");
    let path = std::path::Path::new(&handle.path);
    assert!(path.starts_with(data.path().join("spool").join("run-7")));
    assert_eq!(fs::read_to_string(path).expect("read"), "hello spool");
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(path).expect("meta").permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        handle.sha256,
        "50a9474d0cf89f470a82cfe5418701d4f007166dbf376d6b74a2246a6ec2b7ec"
    );
    assert_eq!(handle.bytes, 11);
    let bad = spool
        .persist(&RunId::new("../x"), &ToolCallId::new("c"), "x")
        .await;
    assert!(bad.is_err());
}
