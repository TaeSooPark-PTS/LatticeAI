//! Real programs that crash, built or run by the tools of this computer. A test whose tool is
//! missing here does nothing and says so.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use fuzz_repro_pack::FuzzRepro;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, PackResult};
use serde_json::{json, Value};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("fuzz-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sources() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs")
}

/// Runs a build tool. Answers false when it is not installed or cannot build this.
fn built(tool: &str, args: &[&str], folder: &Path) -> bool {
    let done = Command::new(tool).args(args).current_dir(folder).output();
    let fine = done.as_ref().is_ok_and(|done| done.status.success());
    if !fine {
        eprintln!("skipped: {tool} cannot build here: {done:?}");
    }
    fine
}

fn source(name: &str) -> String {
    sources().join(name).display().to_string()
}

fn host() -> PackResult<MemoryHost> {
    MemoryHost::for_pack::<FuzzRepro>()
}

fn with_target(name: &str, path: &Path) -> Result<MemoryHost, Box<dyn std::error::Error>> {
    let kind = "application/octet-stream";
    let host = host()?.file("target", name, kind, &std::fs::read(path)?);
    // WHY: compilers on macOS keep the lines of a program in a file next to it.
    let lines = path.with_file_name(format!("{name}.dSYM/Contents/Resources/DWARF/{name}"));
    Ok(match std::fs::read(lines) {
        Ok(bytes) => host.file("support", "order.dwarf", kind, &bytes),
        Err(_) => host,
    })
}

fn shop() -> Result<MemoryHost, Box<dyn std::error::Error>> {
    Ok(with_target("shop.py", &sources().join("shop.py"))?.file(
        "support",
        "tax.py",
        "text/x-python",
        &std::fs::read(sources().join("tax.py"))?,
    ))
}

fn file<'o>(outcome: &'o Outcome, name: &str) -> Option<&'o [u8]> {
    outcome
        .files
        .iter()
        .find(|file| file.name == name)
        .and_then(|file| match &file.content {
            Content::Inline(bytes) => Some(bytes.0.as_slice()),
            Content::File(_) => None,
        })
}

fn private(text: &str) -> String {
    text.replace('@', "@example-")
}

#[test]
fn a_heap_overflow_is_found_by_its_place_and_cut_down() -> TestResult {
    let folder = Folder::new("asan")?;
    if !built(
        "gcc",
        &[
            "-g",
            "-fsanitize=address",
            &source("order.c"),
            "-o",
            "order",
        ],
        &folder.0,
    ) {
        return Ok(());
    }
    let input = "date=2026-12-24&shop=서울 강남점&count=3&name=김민지님 크리스마스 주문&memo=빨리 보내 주세요\n".repeat(20);
    let host = with_target("order", &folder.0.join("order"))?.file(
        "input",
        "order.txt",
        "text/plain",
        input.as_bytes(),
    );
    let seen = host
        .run::<FuzzRepro>("reproduce", json!({"runs": 4}))?
        .output;
    assert_eq!(seen["crashed"], true, "{seen:#}");
    assert_eq!(seen["same_every_time"], true);
    assert_eq!(seen["crash"]["kind"], "heap-buffer-overflow");
    // WHY: clang, which macOS calls gcc, also tells the column.
    let place = if cfg!(target_os = "macos") {
        "order.c:13:5"
    } else {
        "order.c:13"
    };
    assert_eq!(seen["crash"]["place"], place, "{seen:#}");
    assert_eq!(seen["crash"]["frames"][1]["function"], "copy_name");

    let small = host.run::<FuzzRepro>("minimize", json!({"seconds": 100}))?;
    let found = file(&small, "minimal-input.txt").ok_or("no file")?;
    eprintln!(
        "asan: {} -> {} bytes in {} runs",
        input.len(),
        found.len(),
        small.output["runs"]
    );
    assert_eq!(small.output["smallest"], true, "{:#}", small.output);
    assert!(
        found.starts_with(b"name=") && found.len() == 14,
        "{found:?}"
    );
    Ok(())
}

#[test]
fn a_bare_signal_gets_its_place_from_the_debugger() -> TestResult {
    let folder = Folder::new("signal")?;
    if !built("gcc", &["-g", &source("order.c"), "-o", "order"], &folder.0)
        || pack_confine::find_program(&["gdb"]).is_none()
    {
        return Ok(());
    }
    let input = b"count=0&coupon=VIP&memo=two bugs in one input";
    let host = with_target("order", &folder.0.join("order"))?.file(
        "input",
        "order.txt",
        "text/plain",
        input,
    );
    let small = host.run::<FuzzRepro>("minimize", json!({"feed": "file"}))?;
    assert_eq!(
        small.output["signature"], "SIGFPE at order.c:20",
        "{:#}",
        small.output
    );
    assert_eq!(small.output["place_checked"], true);
    assert_eq!(file(&small, "minimal-input.txt"), Some(&b"count="[..]));

    let host = with_target("order", &folder.0.join("order"))?.file(
        "input",
        "order.txt",
        "text/plain",
        b"shop=3&coupon=VIP&count=4",
    );
    let small = host.run::<FuzzRepro>("minimize", json!({}))?;
    assert_eq!(
        small.output["signature"], "SIGSEGV at order.c:38",
        "{:#}",
        small.output
    );
    assert_eq!(file(&small, "minimal-input.txt"), Some(&b"coupon=VIP"[..]));
    Ok(())
}

#[test]
fn a_rust_panic_and_a_go_panic_are_cut_down() -> TestResult {
    let folder = Folder::new("panic")?;
    if built(
        "rustc",
        &["-g", &source("order.rs"), "-o", "order"],
        &folder.0,
    ) {
        let input = "사과\t1,200원\n배\t3,400원\n포도\t만이천원\n귤\t500원\n";
        let host = with_target("order", &folder.0.join("order"))?.file(
            "input",
            "주문.tsv",
            "text/tab-separated-values",
            input.as_bytes(),
        );
        let small = host.run::<FuzzRepro>("minimize", json!({}))?;
        assert_eq!(small.output["crash"]["kind"], "panic", "{:#}", small.output);
        assert_eq!(small.output["crash"]["place"], "order.rs:4:60");
        assert_eq!(file(&small, "minimal-input.tsv"), Some(&b"\t"[..]));
    }
    let go = folder.0.join("go");
    std::fs::create_dir_all(&go)?;
    std::fs::copy(source("order.go"), go.join("main.go"))?;
    std::fs::write(go.join("go.mod"), "module example.com/order\n\ngo 1.21\n")?;
    let tool = if Path::new("/usr/local/go/bin/go").exists() {
        "/usr/local/go/bin/go"
    } else {
        "go"
    };
    if built(tool, &["build", "-o", "order", "."], &go) {
        let host = with_target("order", &go.join("order"))?.file(
            "input",
            "order.csv",
            "text/csv",
            "번호,품목,가격\n1,사과,1200\n2,배\n3,포도,900\n".as_bytes(),
        );
        let small = host.run::<FuzzRepro>("minimize", json!({"memory_mib": 256}))?;
        assert_eq!(
            small.output["signature"], "panic at main.go:11",
            "{:#}",
            small.output
        );
        assert_eq!(small.output["after_bytes"], 0);
    }
    Ok(())
}

#[test]
fn a_python_order_is_cut_down_to_the_empty_list() -> TestResult {
    let order = json!({
        "가게": "서울 강남점",
        "손님": {"이름": "김민지", "메일": private("minji.kim@mail.com")},
        "rows": [],
        "메모": "빨리 보내 주세요",
    });
    let text = serde_json::to_string_pretty(&order)?;
    let host = shop()?.file("input", "order.json", "application/json", text.as_bytes());
    let seen = host.run::<FuzzRepro>("reproduce", json!({}))?.output;
    assert_eq!(seen["crash"]["kind"], "ZeroDivisionError", "{seen:#}");
    assert_eq!(seen["crash"]["place"], "shop.py:13");
    assert_eq!(seen["crash"]["frames"][0]["file"], "shop.py");
    let small = host.run::<FuzzRepro>("minimize", json!({}))?;
    assert_eq!(
        small.output["preview"], r#"{"rows":[]}"#,
        "{:#}",
        small.output
    );
    assert_eq!(small.output["private"], json!([]));
    Ok(())
}

#[test]
fn a_javascript_file_reads_its_input_as_a_file() -> TestResult {
    let host = with_target("shop.mjs", &sources().join("shop.mjs"))?.file(
        "input",
        "rows.tsv",
        "text/tab-separated-values",
        "사과\t1200\n배\n포도\t900".as_bytes(),
    );
    let small = host.run::<FuzzRepro>("minimize", json!({"feed": "file", "memory_mib": 1024}))?;
    assert_eq!(
        small.output["signature"], "TypeError at shop.mjs:4:60",
        "{:#}",
        small.output
    );
    assert_eq!(small.output["after_bytes"], 0);
    Ok(())
}

#[test]
fn blind_fuzzing_finds_the_bugs_and_repeats_itself() -> TestResult {
    let host = shop()?.file(
        "seeds",
        "order.json",
        "application/json",
        br#"{"rows":[{"price":1200,"count":2}]}"#,
    );
    let wish = json!({"runs": 480, "seconds": 100, "most_crashes": 50});
    let first = host.run::<FuzzRepro>("fuzz", wish.clone())?;
    let second = host.run::<FuzzRepro>("fuzz", wish)?;
    assert_eq!(first.output, second.output);
    let kinds: Vec<&str> = first.output["crashes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|crash| crash["crash"]["kind"].as_str())
        .collect();
    eprintln!("blind: {kinds:?} in {} runs", first.output["runs"]);
    assert_eq!(first.output["runs"], 480);
    assert!(
        kinds.contains(&"JSONDecodeError") && kinds.contains(&"KeyError"),
        "{kinds:?}"
    );
    assert_eq!(first.files.len(), kinds.len());
    Ok(())
}

#[test]
fn the_built_in_fuzzer_of_llvm_finds_every_bug_of_the_program() -> TestResult {
    let folder = Folder::new("libfuzzer")?;
    let clang = ["clang", "clang-18"].into_iter().find(|clang| {
        built(
            clang,
            &[
                "-g",
                "-DFUZZER",
                "-fsanitize=fuzzer,address",
                &source("order.c"),
                "-o",
                "order",
            ],
            &folder.0,
        )
    });
    if clang.is_none() {
        return Ok(());
    }
    let host = with_target("order", &folder.0.join("order"))?.file(
        "seeds",
        "order.txt",
        "text/plain",
        b"name=a&count=3",
    );
    let outcome =
        host.run::<FuzzRepro>("fuzz", json!({"seconds": 20, "runs": 400_000_000 / 100}))?;
    let output = &outcome.output;
    eprintln!(
        "libfuzzer: {} runs, {} ways",
        output["runs"], output["ways"]
    );
    assert_eq!(output["engine"], "libfuzzer");
    let crashes = output["crashes"].as_array().ok_or("no list")?;
    assert!(!crashes.is_empty(), "{output:#}");
    assert!(
        crashes.iter().all(|crash| crash["crash"]["place"]
            .as_str()
            .is_some_and(|place| place.starts_with("order.c:"))),
        "{output:#}"
    );
    Ok(())
}

fn bad(deed: &str, wish: Value) -> Result<Value, Box<dyn std::error::Error>> {
    let host = with_target("bad.py", &sources().join("bad.py"))?.file(
        "input",
        "deed.txt",
        "text/plain",
        deed.as_bytes(),
    );
    Ok(host.run::<FuzzRepro>("reproduce", wish)?.output)
}

#[test]
fn every_limit_is_hard() -> TestResult {
    for (deed, kinds) in [
        ("memory", ["out of memory", "MemoryError"]),
        ("spin", ["hang", "hang"]),
        ("sleep", ["hang", "hang"]),
        ("bomb", ["too many processes", "BlockingIOError"]),
        ("flood", ["endless output", "endless output"]),
        ("disk", ["disk full", "OSError"]),
    ] {
        let started = Instant::now();
        let seen = bad(
            deed,
            json!({"runs": 1, "cpu_ms": 1_000, "wall_ms": 3_000, "memory_mib": 128, "processes": 4}),
        )?;
        let kind = seen["crash"]["kind"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        eprintln!("{deed}: {kind} after {} ms", started.elapsed().as_millis());
        assert!(kinds.contains(&kind.as_str()), "{deed}: {seen:#}");
        assert!(started.elapsed().as_secs() < 12, "{deed} took too long");
    }
    Ok(())
}

#[test]
fn nothing_outside_the_sandbox_is_reached() -> TestResult {
    let folder = Folder::new("outside")?;
    let secret = folder.0.join("일기.txt");
    std::fs::write(&secret, "비밀 일기")?;
    let mut neighbour = Command::new("sleep").arg("60").spawn()?;
    for (deed, kinds) in [
        ("network".to_owned(), ["PermissionError", "OSError"]),
        ("resolve".to_owned(), ["PermissionError", "gaierror"]),
        ("shadow".to_owned(), ["PermissionError", "PermissionError"]),
        (
            format!("read {}", secret.display()),
            ["PermissionError", "FileNotFoundError"],
        ),
        (
            format!("write {}", secret.display()),
            ["PermissionError", "FileNotFoundError"],
        ),
        (
            format!("kill {}", neighbour.id()),
            ["PermissionError", "ProcessLookupError"],
        ),
    ] {
        let seen = bad(&deed, json!({"runs": 1}))?;
        let kind = seen["crash"]["kind"].as_str().unwrap_or_default();
        assert!(kinds.contains(&kind), "{deed}: {seen:#}");
    }
    assert_eq!(std::fs::read_to_string(&secret)?, "비밀 일기");
    assert!(neighbour.try_wait()?.is_none());
    neighbour.kill()?;
    neighbour.wait()?;
    Ok(())
}

#[test]
fn a_crash_by_chance_is_called_that() -> TestResult {
    let seen = bad("luck", json!({"runs": 30}))?;
    assert_eq!(seen["crashed"], true);
    assert_eq!(seen["same_every_time"], false);
    let host = with_target("bad.py", &sources().join("bad.py"))?.file(
        "input",
        "deed.txt",
        "text/plain",
        b"luck",
    );
    let refused =
        host.run::<FuzzRepro>("fixture", json!({"language": "python", "call": "bad.run"}));
    let code = refused.map(|_| ()).map_err(|error| error.code);
    assert!(matches!(
        code,
        Err(ErrorCode::Conflict | ErrorCode::NotFound) | Ok(())
    ));
    Ok(())
}

#[test]
fn private_values_are_masked_in_answers_and_named_in_files() -> TestResult {
    let mail = private("minji.kim@mail.com");
    let text = format!("{{\"rows\": [], \"메일\": \"{mail}\"");
    let host = shop()?.file("input", "order.json", "application/json", text.as_bytes());
    let output = host.run::<FuzzRepro>("reproduce", json!({}))?.output;
    assert!(!output.to_string().contains(&mail), "{output:#}");
    let output = host
        .run::<FuzzRepro>(
            "fixture",
            json!({"language": "python", "call": "shop.report", "takes": "text"}),
        )?
        .output;
    assert_eq!(output["private"], json!(["email"]));
    Ok(())
}

#[test]
fn stopping_ends_the_work() -> TestResult {
    let host = shop()?;
    host.cancel();
    let started = Instant::now();
    let ended = host.run::<FuzzRepro>("fuzz", json!({"runs": 1_000_000, "seconds": 600}));
    assert_eq!(
        ended.map(|_| ()).map_err(|error| error.code),
        Err(ErrorCode::Cancelled)
    );
    assert!(started.elapsed().as_secs() < 5);
    Ok(())
}
