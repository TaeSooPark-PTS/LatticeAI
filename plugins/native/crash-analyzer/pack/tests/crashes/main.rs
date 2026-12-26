//! Crash files of every kind, read with the symbols of real programs.

mod build;

use std::path::Path;

use crash_analyzer_pack::CrashAnalyzer;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome};
use serde_json::{json, Value};

/// Name, content, symbol files, format, and name of the program.
type Example = (
    &'static str,
    Vec<u8>,
    &'static [&'static str],
    &'static str,
    &'static str,
);
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAY: [(&str, u64); 4] = [
    ("shop::Order::total", 18),
    ("shop::with_tax", 23),
    ("shop::report", 28),
    ("start", 37),
];

fn stored(name: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/files")
            .join(name),
    )
}

fn host(name: &str, crash: &[u8], symbols: &[&str]) -> TestResult<MemoryHost> {
    let any = "application/octet-stream";
    let mut host = MemoryHost::for_pack::<CrashAnalyzer>()?.file("crash", name, any, crash);
    for symbol in symbols {
        host = host.file("symbols", symbol, any, &stored(symbol)?);
    }
    Ok(host)
}

fn analyze(name: &str, crash: &[u8], symbols: &[&str]) -> TestResult<Value> {
    Ok(host(name, crash, symbols)?
        .run::<CrashAnalyzer>("analyze", json!({"all_threads": true}))?
        .output)
}

fn copy(outcome: &Outcome) -> TestResult<&[u8]> {
    match &outcome.files.first().ok_or("no copy")?.content {
        Content::Inline(bytes) => Ok(&bytes.0),
        Content::File(_) => Err("the copy is not inline".into()),
    }
}

fn frames(answer: &Value) -> Vec<(String, u64)> {
    answer["threads"][0]["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|frame| {
            (
                frame["function"]
                    .as_str()
                    .and_then(|name| name.split('(').next())
                    .unwrap_or("?")
                    .to_owned(),
                frame["line"].as_u64().unwrap_or(0),
            )
        })
        .collect()
}

fn assert_way(answer: &Value) {
    let found = frames(answer);
    for (at, (function, line)) in WAY.iter().enumerate() {
        assert_eq!(
            found.get(at),
            Some(&((*function).to_owned(), *line)),
            "{answer:#}"
        );
    }
    // WHY: the emulator that wrote the core file does not say which address was used.
    if answer["format"] != "core" {
        assert_eq!(answer["reason"]["fault"]["in"], "null", "{answer:#}");
        assert_eq!(answer["hints"][0]["code"], "null_pointer");
    }
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn holds(bytes: &[u8], text: &str) -> bool {
    [text.as_bytes().to_vec(), utf16(text)].iter().any(|text| {
        bytes
            .windows(text.len())
            .any(|part| part == text.as_slice())
    })
}

fn assert_clean(what: &str, bytes: &[u8]) {
    for secret in build::SECRETS {
        assert!(!holds(bytes, secret), "{what} still holds {secret}");
    }
}

#[test]
fn every_format_tells_the_same_way_to_the_same_line() -> TestResult {
    let crashes: [Example; 6] = [
        (
            "Shop.dmp",
            build::minidump(&build::windows()),
            &["Shop.dll", "Shop.pdb"],
            "minidump",
            "Shop.exe",
        ),
        (
            "Shop-mac.dmp",
            build::minidump(&build::mac()),
            &["libShop.dwarf"],
            "minidump",
            "Shop",
        ),
        (
            "order.dmp",
            build::minidump(&build::linux()),
            &["order-arm64"],
            "minidump",
            "order-arm64",
        ),
        (
            "order.core",
            stored("order-arm64.core")?,
            &["order-arm64"],
            "core",
            "order-arm64",
        ),
        (
            "Shop.ips",
            build::ips().into_bytes(),
            &["libShop.dwarf"],
            "apple",
            "Shop",
        ),
        (
            "Shop.crash",
            build::crash().into_bytes(),
            &["libShop.dwarf"],
            "apple",
            "Shop",
        ),
    ];
    for (name, crash, symbols, format, program) in crashes {
        let answer = analyze(name, &crash, symbols)?;
        assert_eq!(answer["format"], format, "{name}");
        assert_eq!(answer["program"], program, "{name}");
        assert_way(&answer);
        assert_eq!(
            answer["modules"][0]["symbols"], "lines",
            "{name}: {answer:#}"
        );
        assert_clean(name, answer.to_string().as_bytes());
    }
    Ok(())
}

#[test]
fn a_shared_copy_holds_no_secret_and_tells_the_same() -> TestResult {
    let crashes: [(&str, Vec<u8>, &[&str]); 5] = [
        (
            "Shop.dmp",
            build::minidump(&build::windows()),
            &["Shop.dll", "Shop.pdb"],
        ),
        (
            "Shop-mac.dmp",
            build::minidump(&build::mac()),
            &["libShop.dwarf"],
        ),
        (
            "order.dmp",
            build::minidump(&build::linux()),
            &["order-arm64"],
        ),
        ("Shop.ips", build::ips().into_bytes(), &["libShop.dwarf"]),
        (
            "Shop.crash",
            build::crash().into_bytes(),
            &["libShop.dwarf"],
        ),
    ];
    for (name, crash, symbols) in crashes {
        let planted = build::SECRETS
            .iter()
            .filter(|secret| holds(&crash, secret))
            .count();
        assert!(planted >= 5, "{name} holds only {planted} of the secrets");
        let outcome = host(name, &crash, &[])?.run::<CrashAnalyzer>("scrub", json!({}))?;
        assert_eq!(outcome.output["left_over"], 0);
        let copy = copy(&outcome)?;
        assert_clean(name, copy);
        assert_clean(name, outcome.output.to_string().as_bytes());
        let before = analyze(name, &crash, symbols)?;
        let after = analyze(name, copy, symbols)?;
        assert_way(&after);
        assert_eq!(frames(&before), frames(&after), "{name}");
        assert_eq!(before["signature"], after["signature"]);
    }
    Ok(())
}

#[test]
fn the_program_file_is_enough_to_walk_and_the_symbol_file_to_name() -> TestResult {
    let crash = build::minidump(&build::windows());
    let answer = analyze("Shop.dmp", &crash, &["Shop.pdb"])?;
    assert_eq!(
        frames(&answer).first().map(|(name, _)| name.as_str()),
        Some("shop::Order::total")
    );
    let answer = analyze("Shop.dmp", &crash, &[])?;
    assert_eq!(answer["modules"][0]["symbols"], "missing");
    assert_eq!(answer["modules"][0]["debug_file"], "Shop.pdb");
    assert_eq!(answer["threads"][0]["frames"][0]["module"], "Shop.exe");
    Ok(())
}

#[test]
fn symbols_of_another_build_are_not_believed() -> TestResult {
    let mut other = build::windows();
    other.modules[0].build[5] ^= 0xff;
    other.modules[0].time ^= 0xff;
    let answer = analyze(
        "Shop.dmp",
        &build::minidump(&other),
        &["Shop.dll", "Shop.pdb"],
    )?;
    assert_eq!(answer["modules"][0]["symbols"], "other_build", "{answer:#}");
    assert!(
        answer["threads"][0]["frames"][0]["line"].is_null(),
        "{answer:#}"
    );
    Ok(())
}

#[test]
fn frames_point_to_the_code_graph() -> TestResult {
    let node = |id: &str, name: &str, path: &str, lines: [u32; 2]| {
        json!({
            "id": id, "kind": "code_symbol", "title": name, "summary": path, "label": {"integrity": "user_direct", "confidentiality": "workspace"},
            "properties": {"repo": "shop", "path": path, "start_line": lines[0],
                           "end_line": lines[1], "qualified_name": format!("shop::{name}")},
            "evidence": []
        })
    };
    let nodes = [
        node("n-total", "Order::total", "src/order.cpp", [15, 20]),
        node("n-report", "report", "src/order.cpp", [26, 30]),
        node("n-other", "report", "src/web/page.cpp", [26, 30]),
    ];
    let nodes = nodes
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()?;
    let crash = build::minidump(&build::windows());
    let answer = host("Shop.dmp", &crash, &["Shop.dll", "Shop.pdb"])?
        .graph(nodes, Vec::new())
        .run::<CrashAnalyzer>("analyze", json!({"code_graph": true}))?
        .output;
    let frames = &answer["threads"][0]["frames"];
    assert_eq!(frames[0]["code"]["id"], "n-total", "{answer:#}");
    assert_eq!(frames[2]["code"]["id"], "n-report", "{answer:#}");
    assert!(frames[3]["code"].is_null(), "{answer:#}");
    Ok(())
}

#[test]
fn logs_of_programs_are_explained_and_cleaned() -> TestResult {
    let logs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../trace/tests/real");
    let mut read = 0;
    let mut with_place = 0;
    for entry in std::fs::read_dir(logs)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut log = std::fs::read_to_string(&path)?;
        log.push_str(&format!(
            "\n{}\n{}\n{}\n",
            build::PASSWORD,
            build::PERSON,
            build::TOKEN
        ));
        let answer = analyze(&name, log.as_bytes(), &[])?;
        assert_eq!(answer["format"], "log", "{name}");
        assert_ne!(answer["reason"]["kind"], "", "{name}: {answer:#}");
        with_place += u32::from(!answer["place"].is_null());
        assert_clean(&name, answer.to_string().as_bytes());
        let outcome = host(&name, log.as_bytes(), &[])?.run::<CrashAnalyzer>("scrub", json!({}))?;
        let copy = copy(&outcome)?;
        assert_clean(&name, copy);
        assert_eq!(
            answer["signature"],
            analyze(&name, copy, &[])?["signature"],
            "{name}"
        );
        read += 1;
    }
    assert!(
        read >= 15 && with_place >= 14,
        "{with_place} places in {read} logs"
    );
    Ok(())
}

#[test]
fn damaged_files_end_with_an_answer_and_never_with_a_panic() -> TestResult {
    let crashes = [
        build::minidump(&build::windows()),
        build::minidump(&build::linux()),
        stored("order-arm64.core")?,
        build::ips().into_bytes(),
        build::crash().into_bytes(),
    ];
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random
    };
    let mut tried = 0;
    for crash in &crashes {
        for round in 0..60 {
            let mut broken = crash.clone();
            if round % 3 == 0 {
                broken.truncate((next() % crash.len() as u64) as usize);
            } else {
                let most = if round % 3 == 1 { 1_024 } else { crash.len() };
                for _ in 0..8 {
                    let at = (next() % most.min(crash.len()) as u64) as usize;
                    broken[at] = [0, 0xff, next() as u8][round % 3];
                }
            }
            for action in ["analyze", "scrub"] {
                let told = host("crash.bin", &broken, &["order-arm64", "Shop.dll"])?
                    .run::<CrashAnalyzer>(action, json!({}));
                if let Err(error) = told {
                    assert_ne!(error.code, ErrorCode::Internal, "{action}: {error:?}");
                }
                tried += 1;
            }
        }
    }
    for symbols in ["Shop.dll", "Shop.pdb", "libShop.dwarf", "order-arm64"] {
        let whole = stored(symbols)?;
        for round in 0..40 {
            let mut broken = whole.clone();
            if round % 2 == 0 {
                broken.truncate((next() % whole.len() as u64) as usize);
            } else {
                for _ in 0..16 {
                    let at = (next() % whole.len() as u64) as usize;
                    broken[at] = next() as u8;
                }
            }
            host("Shop.dmp", &build::minidump(&build::windows()), &[])?
                .file("symbols", symbols, "application/octet-stream", &broken)
                .run::<CrashAnalyzer>("analyze", json!({}))?;
            tried += 1;
        }
    }
    eprintln!("{tried} damaged files");
    Ok(())
}

#[test]
fn files_that_are_no_crash_are_explained() -> TestResult {
    let cases: [(&[u8], &str); 5] = [
        (b"MZ\x90\0", "symbol file"),
        (b"\x1f\x8b\x08\0", "gzip"),
        (b"PK\x03\x04", "ZIP"),
        (b"PAGEDU64", "whole Windows system"),
        (b"\0\0\0\0", "known kind"),
    ];
    for (bytes, words) in cases {
        let error = analyze("file.bin", bytes, &[]).err().ok_or("accepted")?;
        assert!(error.to_string().contains(words), "{error}");
    }
    let error = analyze("shop", &stored("order-arm64")?, &[])
        .err()
        .ok_or("accepted")?;
    assert!(error.to_string().contains("not a crash"), "{error}");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn the_analyzer_has_no_network_and_starts_no_program() -> TestResult {
    let answer = std::thread::spawn(|| -> Result<(), String> {
        analyze("Shop.ips", build::ips().as_bytes(), &[]).map_err(|error| error.to_string())?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0");
        assert!(listener.is_err(), "a socket opened");
        assert!(std::net::UdpSocket::bind("127.0.0.1:0").is_err());
        assert!(std::net::TcpStream::connect("127.0.0.1:9")
            .is_err_and(|error| { error.kind() != std::io::ErrorKind::ConnectionRefused }));
        assert!(std::process::Command::new("/bin/true").status().is_err());
        Ok(())
    });
    answer.join().map_err(|_| "the thread stopped")??;
    Ok(())
}
