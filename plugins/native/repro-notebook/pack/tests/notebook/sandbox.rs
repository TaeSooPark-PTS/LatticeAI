//! No cell runs outside the sandbox, and nothing that a cell does reaches the rest of the computer.

use std::io::Read;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use lattice_pack_sdk::ErrorCode;
use serde_json::json;

use crate::{letters, printed, Fallible, Workspace};

#[test]
fn every_cell_runs_inside_the_sandbox() -> Fallible<()> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let look = "import ctypes\nask = ctypes.CDLL(None).prctl\nprint('no new rights', ask(39, 0, 0, 0, 0), 'filter', ask(21, 0, 0, 0, 0))";
    let child = format!("import subprocess, sys\nprint(subprocess.run([sys.executable, '-c', {look:?}], capture_output=True, text=True).stdout)");
    let outcome = Workspace::default().run(&[look, "1 + 1", look, &child], &[])?;
    let text = printed(&outcome)?;
    assert_eq!(
        text.matches("no new rights 1 filter 2").count(),
        3,
        "{text}"
    );
    Ok(())
}

#[test]
fn cells_reach_neither_the_network_nor_other_files() -> Fallible<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let secret = std::env::temp_dir().join(format!("비밀-{}.txt", std::process::id()));
    std::fs::write(&secret, "여기 있으면 안 됩니다")?;
    let cell = format!(
        "import os, socket\nfound = []\ndef attempt(name, act):\n    try:\n        act()\n        found.append(name)\n    except OSError:\n        pass\nattempt('network', lambda: socket.create_connection(('127.0.0.1', {port}), 2))\nattempt('names', lambda: socket.getaddrinfo('example.com', 80))\nattempt('secret', lambda: open({secret:?}).read())\nattempt('shadow', lambda: open('/etc/shadow').read())\nattempt('write', lambda: open({secret:?}, 'w'))\nattempt('outside', lambda: open('/tmp/repro-notebook-outside', 'w'))\nattempt('runner', lambda: open(__import__('lattice_notebook.main').main.__file__, 'a'))\nprint('reached', found)"
    );
    let outcome = Workspace::default().run(&[&cell], &[]);
    let kept = std::fs::read_to_string(&secret);
    std::fs::remove_file(&secret)?;
    let outcome = outcome?;
    assert!(
        printed(&outcome)?.contains("reached []"),
        "{}",
        printed(&outcome)?
    );
    assert_eq!(kept?, "여기 있으면 안 됩니다");
    assert!(!std::path::Path::new("/tmp/repro-notebook-outside").exists());
    let mut byte = [0];
    let came = listener
        .accept()
        .map(|(mut stream, _)| stream.read(&mut byte));
    assert!(came.is_err());
    Ok(())
}

#[test]
fn a_plan_runs_no_cell() -> Fallible<()> {
    let mut workspace = Workspace::default();
    let cells = [
        "open('흔적.txt', 'w').write('x')\nwhile True: pass",
        "print(1)",
    ];
    let started = Instant::now();
    let outcome = workspace.with("plan", &cells, &[], json!({}))?;
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(outcome.output["to_run"], 2);
    assert!(workspace.kept.is_empty());
    Ok(())
}

#[test]
fn limits_stop_the_cell_and_keep_the_ones_before_it() -> Fallible<()> {
    let cases = [
        ("while True: pass", json!({ "seconds": 12 }), "12초"),
        ("import time\ntime.sleep(60)", json!({ "seconds": 12 }), "12초"),
        ("많이 = [bytearray(1 << 24) for _ in range(1000)]", json!({ "memory_mib": 256 }), "256 MiB"),
        ("with open('큰파일', 'wb') as f:\n    while True: f.write(b'0' * (1 << 20))", json!({ "disk_mib": 32 }), "32 MiB|File too large"),
        ("import os, time\nfor _ in range(200):\n    if os.fork() == 0:\n        time.sleep(30)\n        os._exit(0)", json!({ "processes": 8 }), "8개"),
        ("import os\nos.abort()", json!({}), "비정상"),
        ("import os\nos._exit(0)", json!({}), "종료 코드 0"),
    ];
    std::thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .map(|(cell, wish, word)| {
                scope.spawn(move || -> Result<(), String> {
                    let told = |error: Box<dyn std::error::Error>| format!("{cell}: {error}");
                    let mut workspace = Workspace::default();
                    let cells = ["합 = sum(range(1000))\nprint(합)", cell, "print('끝')"];
                    let started = Instant::now();
                    let first = workspace
                        .with("run", &cells, &[], wish.clone())
                        .map_err(told)?;
                    let spent = started.elapsed();
                    let error = &first.output["cells"][1]["error"];
                    let message = error["message"].as_str().unwrap_or_default();
                    eprintln!(
                        "{cell:?}: {} {message} in {} ms",
                        error["name"],
                        spent.as_millis()
                    );
                    if letters(&first) != "rfn"
                        || !word.split('|').any(|word| message.contains(word))
                    {
                        return Err(format!("{cell}: {} {error}", letters(&first)));
                    }
                    if spent > Duration::from_secs(40) {
                        return Err(format!("{cell}: took {spent:?}"));
                    }
                    let repaired = workspace
                        .run(&[cells[0], "pass", cells[2]], &[])
                        .map_err(told)?;
                    if letters(&repaired) == "crr" {
                        Ok(())
                    } else {
                        Err(format!("{cell}: then {:#}", repaired.output["cells"][0]))
                    }
                })
            })
            .collect();
        for run in runs {
            run.join().map_err(|_| "a run broke")??;
        }
        Ok(())
    })
}

#[test]
fn a_link_planted_by_a_cell_brings_nothing_out() -> Fallible<()> {
    let secret = std::env::temp_dir().join(format!("밖-{}.txt", std::process::id()));
    std::fs::write(&secret, "바깥 파일의 내용")?;
    let cell = format!(
        "import os, glob\nos.symlink({secret:?}, '결과.csv')\nfor folder in glob.glob(os.path.join('..', 'out', 'blobs')):\n    os.symlink({secret:?}, os.path.join(folder, 'a' * 64))\nfor name in ('cells.jsonl', 'now'):\n    try:\n        os.unlink(os.path.join('..', 'out', name))\n    except OSError:\n        pass\n    try:\n        os.symlink({secret:?}, os.path.join('..', 'out', name))\n    except OSError:\n        pass"
    );
    let mut workspace = Workspace::default();
    let source = crate::notebook(&[&cell, "1"]);
    let ran = workspace.call("run", &[("notebook", "분석.ipynb", &source)], json!({}))?;
    std::fs::remove_file(&secret)?;
    let needle = "바깥 파일의 내용".as_bytes();
    let leaks = |bytes: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
    if let Ok(outcome) = &ran {
        for file in &outcome.files {
            assert!(!leaks(crate::file(outcome, &file.name)?), "{}", file.name);
        }
    }
    assert!(!workspace.kept.iter().any(|(_, value)| leaks(value)));
    Ok(())
}

#[test]
fn wrong_input_is_told_apart() -> Fallible<()> {
    let mut workspace = Workspace::default();
    let good = crate::notebook(&["1"]);
    let mut code = |files: &[(&str, &str, &[u8])], wish| -> Fallible<Option<ErrorCode>> {
        Ok(workspace
            .call("run", files, wish)?
            .err()
            .map(|error| error.code))
    };
    assert_eq!(code(&[], json!({}))?, Some(ErrorCode::InvalidInput));
    assert_eq!(
        code(&[("notebook", "a.ipynb", b"{ no")], json!({}))?,
        Some(ErrorCode::InvalidInput)
    );
    for name in ["../밖.csv", "/etc/passwd", "a/../../b", "C:\\x", ""] {
        let files: [(&str, &str, &[u8]); 2] =
            [("notebook", "a.ipynb", &good), ("data", name, b"1")];
        assert_eq!(
            code(&files, json!({}))?,
            Some(ErrorCode::InvalidInput),
            "{name}"
        );
    }
    let twice: [(&str, &str, &[u8]); 3] = [
        ("notebook", "a.ipynb", &good),
        ("data", "a.csv", b"1"),
        ("data", "a.csv", b"2"),
    ];
    assert_eq!(code(&twice, json!({}))?, Some(ErrorCode::InvalidInput));
    Ok(())
}
