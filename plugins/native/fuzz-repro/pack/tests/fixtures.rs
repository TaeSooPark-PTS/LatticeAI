//! The tests that the pack writes are run by the tools they are for. Each must fail while the bug
//! is there, because it is the bug that they show.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use fuzz_repro_pack::FuzzRepro;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode};
use serde_json::{json, Value};

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("fixture-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/programs")
        .join(name)
}

/// Lets the pack write a test and puts its files into the folder.
fn write(folder: &Folder, input: &[u8], name: &str, wish: Value) -> Fallible<Vec<String>> {
    let host =
        MemoryHost::for_pack::<FuzzRepro>()?.file("input", name, "application/octet-stream", input);
    let outcome = host.run::<FuzzRepro>("fixture", wish)?;
    assert_eq!(outcome.files.len(), outcome.proposals.len());
    let mut paths = Vec::new();
    let listed = outcome.output["files"].as_array().ok_or("no list")?;
    for (file, listed) in outcome.files.into_iter().zip(listed) {
        assert_eq!(listed["file"], file.name.as_str());
        let name = listed["path"].as_str().ok_or("no path")?;
        let path = folder.0.join(name);
        std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
        if let Content::Inline(bytes) = file.content {
            std::fs::write(path, bytes.0)?;
        }
        paths.push(name.to_owned());
    }
    Ok(paths)
}

fn run(folder: &Folder, tool: &str, args: &[&str]) -> Fallible<Option<Output>> {
    match Command::new(tool)
        .args(args)
        .current_dir(&folder.0)
        .env("RUST_BACKTRACE", "0")
        .env("GOCACHE", std::env::temp_dir().join("fixture-go-cache"))
        .env("GOFLAGS", "-mod=mod")
        .output()
    {
        Ok(output) => Ok(Some(output)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipped: no {tool} here");
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn said(output: &Output) -> String {
    [&output.stdout[..], &output.stderr[..]]
        .map(String::from_utf8_lossy)
        .concat()
}

/// Bytes and letters that are easy to write wrongly into source code.
fn awkward() -> String {
    "가\"\\\n\t'%s ??/ \u{202e}\u{200b}é\u{7}123\"\"\" */ {input}".to_owned()
}

#[test]
fn rust_tests_carry_the_input_exactly() -> Fallible<()> {
    let folder = Folder::new("rust")?;
    let text = awkward();
    let long = text.repeat(10);
    let lib = format!(
        "pub mod shop {{\n    pub fn text(input: &str) {{ assert!(input != {text:?}, \"same text\"); }}\n    pub fn bytes(input: &[u8]) {{ assert!(input != {bytes:?}, \"same bytes\"); }}\n    pub fn long(input: &str) {{ assert!(input != {long:?}, \"same long\"); }}\n}}\n",
        bytes = b"\xff\x00\x011\"\\",
    );
    std::fs::write(folder.0.join("order.rs"), lib)?;
    write(
        &folder,
        text.as_bytes(),
        "a.txt",
        json!({"language": "rust", "call": "order::shop::text", "takes": "text", "name": "plain"}),
    )?;
    write(
        &folder,
        b"\xff\x00\x011\"\\",
        "a",
        json!({"language": "rust", "call": "order::shop::bytes", "name": "raw"}),
    )?;
    let paths = write(
        &folder,
        long.as_bytes(),
        "a.txt",
        json!({"language": "rust", "call": "order::shop::long", "takes": "text", "name": "long"}),
    )?;
    assert_eq!(paths, ["tests/long.rs", "tests/fixtures/long.txt"]);
    let Some(built) = run(&folder, "rustc", &["--crate-type", "rlib", "order.rs"])? else {
        return Ok(());
    };
    assert!(built.status.success(), "{}", said(&built));
    for (name, wanted) in [
        ("plain", "same text"),
        ("raw", "same bytes"),
        ("long", "same long"),
    ] {
        let test = format!("tests/{name}.rs");
        let built = run(
            &folder,
            "rustc",
            &[
                "--test",
                "--edition",
                "2021",
                &test,
                "--extern",
                "order=liborder.rlib",
                "-o",
                name,
            ],
        )?
        .ok_or("rustc is gone")?;
        assert!(built.status.success(), "{}", said(&built));
        let ran = Command::new(folder.0.join(name))
            .current_dir(&folder.0)
            .output()?;
        assert!(
            !ran.status.success() && said(&ran).contains(wanted),
            "{name}: {}",
            said(&ran)
        );
    }
    Ok(())
}

#[test]
fn python_tests_show_the_crash() -> Fallible<()> {
    let folder = Folder::new("python")?;
    for name in ["shop.py", "tax.py"] {
        std::fs::copy(source(name), folder.0.join(name))?;
    }
    let check = format!(
        "def same(data):\n    assert data != {:?}.encode().decode(), 'same text'\n",
        "가\u{200b}\"\\"
    );
    std::fs::write(
        folder.0.join("check.py"),
        check.replace("\\u{200b}", "\\u200b"),
    )?;
    write(
        &folder,
        br#"{"rows":[]}"#,
        "a.json",
        json!({"language": "python", "call": "shop.report", "takes": "text", "crash": "ZeroDivisionError at shop.py:13"}),
    )?;
    write(
        &folder,
        "가\u{200b}\"\\".as_bytes(),
        "a.txt",
        json!({"language": "python", "call": "check.same", "takes": "text", "name": "letters"}),
    )?;
    write(
        &folder,
        awkward().repeat(9).as_bytes(),
        "a.txt",
        json!({"language": "python", "call": "shop.report", "name": "long", "takes": "text"}),
    )?;
    write(
        &folder,
        b"{",
        "a.txt",
        json!({"language": "python", "program": "./program", "name": "whole"}),
    )?;
    std::fs::write(
        folder.0.join("program"),
        "#!/usr/bin/env python3\nraise SystemExit(int('x'))\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            folder.0.join("program"),
            std::fs::Permissions::from_mode(0o755),
        )?;
    }
    for (name, wanted) in [
        ("crash_regression", "ZeroDivisionError"),
        ("letters", "same text"),
        ("long", "JSONDecodeError"),
        ("whole", "Traceback"),
    ] {
        let module = format!("tests.test_{name}");
        let Some(ran) = run(&folder, "python3", &["-m", "unittest", &module])? else {
            return Ok(());
        };
        assert!(
            !ran.status.success() && said(&ran).contains(wanted),
            "{name}: {}",
            said(&ran)
        );
    }
    Ok(())
}

#[test]
fn c_tests_show_the_crash() -> Fallible<()> {
    let folder = Folder::new("c")?;
    let text = awkward();
    let wanted: Vec<String> = text.bytes().map(|byte| byte.to_string()).collect();
    let check = format!(
        "#include <stdint.h>\n#include <stddef.h>\n#include <stdlib.h>\n#include <string.h>\nint same(const uint8_t *data, size_t size) {{\n    static const uint8_t wanted[] = {{{}}};\n    if (size % sizeof wanted == 0 && memcmp(data, wanted, sizeof wanted) == 0) exit(42);\n    return 0;\n}}\n",
        wanted.join(","),
    );
    std::fs::write(folder.0.join("check.c"), check)?;
    write(
        &folder,
        text.as_bytes(),
        "a",
        json!({"language": "c", "call": "same", "name": "short"}),
    )?;
    write(
        &folder,
        text.repeat(9).as_bytes(),
        "a",
        json!({"language": "c", "call": "same", "name": "long"}),
    )?;
    for name in ["short", "long"] {
        let test = format!("tests/{name}.c");
        let Some(built) = run(
            &folder,
            "cc",
            &["-Wall", "-Werror", "check.c", &test, "-o", name],
        )?
        else {
            return Ok(());
        };
        assert!(built.status.success(), "{}", said(&built));
        let ran = Command::new(folder.0.join(name))
            .current_dir(folder.0.join("tests"))
            .output()?;
        assert_eq!(ran.status.code(), Some(42), "{name}: {}", said(&ran));
    }
    Ok(())
}

#[test]
fn go_tests_run_the_input_from_the_corpus() -> Fallible<()> {
    let folder = Folder::new("go")?;
    std::fs::copy(source("order.go"), folder.0.join("order.go"))?;
    std::fs::write(
        folder.0.join("go.mod"),
        "module example.com/order\n\ngo 1.21\n",
    )?;
    let paths = write(
        &folder,
        "사과,\"배\"".as_bytes(),
        "a.csv",
        json!({"language": "go", "call": "Third", "takes": "text", "name": "third_field"}),
    )?;
    assert_eq!(
        paths,
        [
            "third_field_test.go",
            "testdata/fuzz/FuzzThirdField/third_field"
        ]
    );
    let tool = if Path::new("/usr/local/go/bin/go").exists() {
        "/usr/local/go/bin/go"
    } else {
        "go"
    };
    let Some(ran) = run(&folder, tool, &["test", "./..."])? else {
        return Ok(());
    };
    assert!(
        !ran.status.success() && said(&ran).contains("index out of range [2] with length 2"),
        "{}",
        said(&ran)
    );
    Ok(())
}

#[test]
fn javascript_tests_show_the_crash() -> Fallible<()> {
    let folder = Folder::new("js")?;
    std::fs::copy(source("shop.mjs"), folder.0.join("shop.mjs"))?;
    let check = format!(
        "export function same(data) {{ if (data === {}) throw new Error(\"same text\"); }}\n",
        serde_json::to_string(&awkward())?
    );
    std::fs::write(folder.0.join("check.mjs"), check)?;
    write(
        &folder,
        "배".as_bytes(),
        "a.tsv",
        json!({"language": "javascript", "call": "rows", "module": "../shop.mjs", "takes": "text", "name": "short"}),
    )?;
    write(
        &folder,
        awkward().as_bytes(),
        "a.tsv",
        json!({"language": "javascript", "call": "same", "module": "../check.mjs", "takes": "text", "name": "letters"}),
    )?;
    write(
        &folder,
        "배".repeat(100).as_bytes(),
        "a.tsv",
        json!({"language": "javascript", "call": "rows", "module": "../shop.mjs", "takes": "text", "name": "long"}),
    )?;
    for (name, wanted) in [
        ("short", "reading 'trim'"),
        ("letters", "same text"),
        ("long", "reading 'trim'"),
    ] {
        let test = format!("tests/{name}.test.mjs");
        let Some(ran) = run(&folder, "node", &["--test", &test])? else {
            return Ok(());
        };
        assert!(
            !ran.status.success() && said(&ran).contains(wanted),
            "{name}: {}",
            said(&ran)
        );
    }
    Ok(())
}

#[test]
fn names_cannot_smuggle_code_into_a_test() -> Fallible<()> {
    for wish in [
        json!({"language": "rust", "call": "a(); std::process::exit"}),
        json!({"language": "python", "call": "os.system('x') or shop"}),
        json!({"language": "c", "call": "parse", "module": "a.h\"\n#include \"b.h"}),
        json!({"language": "go", "call": "Parse", "module": "main\nimport \"os\""}),
        json!({"language": "python", "call": "shop.report", "name": "a/../../b"}),
        json!({"language": "python"}),
    ] {
        let host = MemoryHost::for_pack::<FuzzRepro>()?.file("input", "a.txt", "text/plain", b"x");
        let code = host
            .run::<FuzzRepro>("fixture", wish.clone())
            .map(|_| ())
            .map_err(|error| error.code);
        assert_eq!(code, Err(ErrorCode::InvalidInput), "{wish}");
    }
    Ok(())
}
