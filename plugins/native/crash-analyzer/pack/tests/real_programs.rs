//! A real program that crashes on this Linux computer in five ways, and the core files that the
//! kernel writes. The debugger of the system tells what the right answer is.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

use crash_analyzer_pack::CrashAnalyzer;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::Content;
use serde_json::{json, Value};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PLANTED: [&str; 5] = [
    "Hunter2-Seoul",
    "minji",
    "010-2345-6789",
    "abcDEF123456",
    "not-a-real-key",
];

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A shell from before the analyzer gave up the right to start programs.
struct Shell {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Shell {
    fn new(folder: &Path) -> TestResult<Self> {
        let mut child = Command::new("sh")
            .current_dir(folder)
            .env("API_KEY", "not-a-real-key-7781")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().ok_or("no input")?;
        let output = BufReader::new(child.stdout.take().ok_or("no output")?);
        Ok(Self {
            child,
            input,
            output,
        })
    }

    fn run(&mut self, command: &str) -> TestResult<(bool, String)> {
        writeln!(
            self.input,
            "{{ {command}; }} </dev/null; echo; echo \"done-$?\""
        )?;
        let mut told = String::new();
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line)? == 0 {
                return Err("the shell ended".into());
            }
            if let Some(code) = line.strip_prefix("done-") {
                return Ok((code.trim() == "0", told));
            }
            told.push_str(&line);
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn any(folder: &Path, crash: &str, symbols: &[&str]) -> TestResult<MemoryHost> {
    let kind = "application/octet-stream";
    let mut host = MemoryHost::for_pack::<CrashAnalyzer>()?.file(
        "crash",
        crash,
        kind,
        &std::fs::read(folder.join(crash))?,
    );
    for name in symbols {
        host = host.file("symbols", name, kind, &std::fs::read(folder.join(name))?);
    }
    Ok(host)
}

fn analyze(folder: &Path, crash: &str, symbols: &[&str]) -> TestResult<Value> {
    Ok(any(folder, crash, symbols)?
        .run::<CrashAnalyzer>("analyze", json!({}))?
        .output)
}

/// `function:line` of the frames in the program itself.
fn own_frames(answer: &Value) -> Vec<String> {
    answer["threads"][0]["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|frame| frame["own"] == true && !frame["line"].is_null())
        .map(|frame| {
            format!(
                "{}:{}",
                frame["function"].as_str().unwrap_or("?"),
                frame["line"]
            )
        })
        .collect()
}

/// The same from the words of gdb, which knows the lines of the C library too, and which shows the first frame once more when it starts: `#1  0x… in with_tax (order=…) at /home/…/shop.c:25`.
fn frames_of_gdb(told: &str) -> Vec<String> {
    let start = told.rfind("#0 ").unwrap_or(0);
    told[start..]
        .lines()
        .filter(|line| line.starts_with('#'))
        .filter_map(|line| {
            let (before, place) = line.rsplit_once(" at ")?;
            let (file, line) = place.rsplit_once(':')?;
            if !file.ends_with("shop.c") {
                return None;
            }
            let line = line.trim();
            let before = before.split_once(" in ").map_or_else(
                || before.split_whitespace().nth(1).unwrap_or_default(),
                |(_, name)| name,
            );
            Some(format!("{}:{line}", before.split([' ', '(']).next()?))
        })
        .collect()
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

#[test]
fn real_core_files_read_as_in_the_debugger() -> TestResult {
    let folder = Folder(std::env::temp_dir().join(format!("crash-test-{}", std::process::id())));
    std::fs::create_dir_all(&folder.0)?;
    let here = folder.0.as_path();
    let pattern = std::fs::read_to_string("/proc/sys/kernel/core_pattern").unwrap_or_default();
    if pattern.trim() != "core" {
        eprintln!("skipped: core files go to {}", pattern.trim());
        return Ok(());
    }
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files/shop.c"),
        here.join("shop.c"),
    )?;
    let mut shell = Shell::new(here)?;
    let build = "gcc -g -O2 -pthread -o shop shop.c && objcopy --only-keep-debug shop shop.debug \
                 && strip -o shop-stripped shop && command -v gdb && ulimit -c unlimited";
    if !shell.run(build)?.0 {
        eprintln!("skipped: gcc, binutils or gdb is missing");
        return Ok(());
    }
    for (way, function, fault, hint) in [
        ("null", "price_of", "null", "null_pointer"),
        ("wild", "price_of", "impossible", "corrupt_pointer"),
        ("jump", "main", "null", "bad_call"),
        ("deep", "deeper", "stack_end", "endless_recursion"),
        ("abort", "main", "", ""),
    ] {
        shell.run(&format!("rm -f core core.*; ./shop {way} >/dev/null 2>&1"))?;
        shell.run(&format!("mv core* {way}.core"))?;
        let core = format!("{way}.core");
        if !here.join(&core).exists() {
            return Err(format!("no core file for {way}").into());
        }
        let gdb = "gdb -batch -nx -ex 'set width 0' -ex 'bt 20'";
        let (_, right) = shell.run(&format!("{gdb} shop {core} 2>/dev/null"))?;
        let right = frames_of_gdb(&right);
        assert!(!right.is_empty(), "gdb tells nothing about {way}");

        let clock = Instant::now();
        let answer = analyze(here, &core, &["shop-stripped", "shop.debug"])?;
        let took = clock.elapsed();
        let found = own_frames(&answer);
        let most = right.len().min(found.len()).min(12);
        assert!(most > 0, "{way}: {answer:#}");
        assert_eq!(found[..most], right[..most], "{way}: {answer:#}");
        assert_eq!(answer["place"]["function"], function, "{way}: {answer:#}");
        if !fault.is_empty() {
            assert_eq!(answer["reason"]["fault"]["in"], fault, "{way}: {answer:#}");
            assert_eq!(answer["hints"][0]["code"], hint, "{way}: {answer:#}");
        }
        assert_eq!(answer["thread_count"], 2);

        let whole = std::fs::read(here.join(&core))?;
        for secret in PLANTED {
            assert!(
                holds(&whole, secret),
                "the core file of {way} never held {secret}"
            );
            assert!(
                !holds(answer.to_string().as_bytes(), secret),
                "the answer tells {secret}"
            );
        }
        let outcome = any(here, &core, &[])?.run::<CrashAnalyzer>("scrub", json!({}))?;
        let Content::Inline(copy) = &outcome.files.first().ok_or("no copy")?.content else {
            return Err("the copy is not inline".into());
        };
        for secret in PLANTED {
            assert!(!holds(&copy.0, secret), "the copy of {way} holds {secret}");
            let wide: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(!copy.0.windows(wide.len()).any(|part| part == wide));
        }
        std::fs::write(here.join("safe.core"), &copy.0)?;
        let again = analyze(here, "safe.core", &["shop-stripped", "shop.debug"])?;
        assert_eq!(own_frames(&again), found, "{way}");
        let (_, told) = shell.run(&format!("{gdb} shop safe.core 2>/dev/null"))?;
        assert_eq!(
            frames_of_gdb(&told),
            right,
            "gdb reads the copy of {way} differently"
        );
        eprintln!(
            "{way}: {} frames in {took:?}, {} -> {} bytes",
            found.len(),
            whole.len(),
            copy.0.len()
        );
    }
    Ok(())
}
