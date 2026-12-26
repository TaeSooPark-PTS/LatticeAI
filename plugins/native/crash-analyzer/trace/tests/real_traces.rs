//! Every file in `tests/real` was printed by a real program that crashed.

use pack_trace::{main_crash, read, Language, Role, Trace};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn real(name: &str) -> Result<Vec<Trace>, std::io::Error> {
    let path = format!("{}/tests/real/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    Ok(read(&std::fs::read_to_string(path)?))
}

#[test]
fn every_real_crash_gets_its_kind_and_place() -> TestResult {
    let expected = [
        (
            "asan-overflow",
            Language::Native,
            "heap-buffer-overflow at a.c:5",
            6,
        ),
        (
            "asan-use-after-free",
            Language::Native,
            "heap-use-after-free at a.c:6",
            5,
        ),
        (
            "ubsan",
            Language::Native,
            "signed integer overflow at a.c:7:52",
            1,
        ),
        ("assert", Language::Native, "assertion failed at a.c:8", 1),
        ("cxx", Language::Native, "std::out_of_range", 0),
        ("gdb", Language::Native, "SIGSEGV at a.c:8", 1),
        ("lldb", Language::Native, "SIGSEGV at a.c:8:254", 4),
        ("go", Language::Go, "panic at main.go:7", 2),
        (
            "java",
            Language::Java,
            "IllegalStateException at F.java:2",
            2,
        ),
        ("node", Language::Javascript, "TypeError at d.js:1:55", 4),
        (
            "node-sync",
            Language::Javascript,
            "TypeError at d.js:1:55",
            10,
        ),
        ("php", Language::Php, "DivisionByZeroError at p.php:1", 3),
        ("python", Language::Python, "ZeroDivisionError at c.py:4", 2),
        (
            "python-chained",
            Language::Python,
            "RuntimeError at c.py:9",
            2,
        ),
        (
            "python-segv",
            Language::Python,
            "Segmentation fault at c.py:11",
            2,
        ),
        ("ruby", Language::Ruby, "ZeroDivisionError at r.rb:1", 5),
        ("rust-panic", Language::Rust, "panic at b.rs:2:60", 1),
        ("rust-backtrace", Language::Rust, "panic at b.rs:2:60", 3),
    ];
    let mut wrong = Vec::new();
    for (name, language, signature, frames) in expected {
        let traces = real(name)?;
        let got = main_crash(&traces)
            .map(|trace| (trace.language, trace.signature(), trace.frames.len()));
        if got != Some((language, signature.to_owned(), frames)) {
            wrong.push(format!("{name}: {got:?} {traces:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[test]
fn causes_and_memory_history_are_kept_apart() -> TestResult {
    let python = real("python-chained")?;
    assert_eq!(python.len(), 2);
    assert_eq!(python[0].role, Role::Cause);
    assert_eq!(python[0].signature(), "JSONDecodeError at c.py:7");
    assert_eq!(python[1].message, "설정을 읽지 못했습니다");
    assert_eq!(python[1].frames[0].function.as_deref(), Some("load"));

    let java = real("java")?;
    assert_eq!(java[1].role, Role::Cause);
    assert_eq!(java[1].signature(), "NullPointerException at F.java:1");
    assert_eq!(java[0].thread.as_deref(), Some("main"));

    let freed = real("asan-use-after-free")?;
    let titles: Vec<&str> = freed.iter().map(|trace| trace.kind.as_str()).collect();
    assert_eq!(
        titles,
        ["heap-use-after-free", "freed by", "previously allocated by"]
    );
    assert_eq!(freed[1].top().and_then(|frame| frame.line), Some(6));
    Ok(())
}

#[test]
fn a_log_with_times_before_every_line_is_read_too() -> TestResult {
    let plain = std::fs::read_to_string(format!(
        "{}/tests/real/python.txt",
        env!("CARGO_MANIFEST_DIR")
    ))?;
    let logged: String = plain
        .lines()
        .enumerate()
        .map(|(at, line)| format!("2026-12-24T09:10:{at:02}.123Z 주문서버[4012]: {line}\n"))
        .collect();
    assert_eq!(read(&logged), read(&plain));
    let colored = plain.replace(
        "ZeroDivisionError",
        "\u{1b}[1;35mZeroDivisionError\u{1b}[0m",
    );
    assert_eq!(read(&colored), read(&plain));
    Ok(())
}

#[test]
fn other_systems_are_read_by_their_shape() {
    let samples = [
        (
            "Unhandled exception. System.NullReferenceException: Object reference not set.\n   at Shop.Order.Total(List`1 rows) in C:\\src\\Shop\\Order.cs:line 41\n   at Shop.Program.Main(String[] args) in C:\\src\\Shop\\Program.cs:line 9\n",
            "NullReferenceException at Order.cs:41",
        ),
        (
            "Shop/main.swift:12: Fatal error: Index out of range\n",
            "Fatal error at main.swift:12",
        ),
        (
            "libc++abi: terminating due to uncaught exception of type std::runtime_error: 열 수 없음\n",
            "std::runtime_error",
        ),
        (
            "Assertion failed: (rows > 0), function total, file shop.c, line 88.\n",
            "assertion failed at shop.c:88",
        ),
        (
            "*** stack smashing detected ***: terminated\n",
            "stack smashing detected",
        ),
        ("free(): invalid pointer\n", "free(): invalid pointer"),
        (
            "TypeError: rows is undefined\ntotal@https://shop.example/app.js:10:5\nrun@https://shop.example/app.js:22:3\n",
            "TypeError at app.js:10:5",
        ),
        (
            "signal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x0\nbacktrace:\n      #00 pc 000000000001a2b4  /apex/com.android.runtime/lib64/bionic/libc.so (memcpy+20)\n      #01 pc 00000000000007f0  /data/app/shop/lib/arm64/libshop.so (Java_shop_total+44)\n",
            "SIGSEGV at Java_shop_total",
        ),
    ];
    for (text, signature) in samples {
        let traces = read(text);
        assert_eq!(
            traces.first().map(Trace::signature).as_deref(),
            Some(signature),
            "{traces:#?}"
        );
    }
}

#[test]
fn everyday_text_is_no_crash() {
    let text = "오늘 회의록\n1. 매출 보고: 정상\nError rate went down to 2%.\nat 3 PM we meet (room 4)\n파일: 보고서.docx\nnode: ready\npanic buying is over\n";
    assert_eq!(read(text), Vec::new());
}

#[test]
fn an_endless_recursion_stays_small() {
    let mut text = String::from("Traceback (most recent call last):\n");
    for _ in 0..5_000 {
        text.push_str("  File \"a.py\", line 2, in f\n    f()\n");
    }
    text.push_str("RecursionError: maximum recursion depth exceeded\n");
    let traces = read(&text);
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].frames.len(), pack_trace::MOST_FRAMES);
}

/// Printed on macOS, where the lines of a program are in a file that may be missing.
#[test]
fn a_program_without_its_debug_file_still_has_a_place() {
    let overflow = "==4821==ERROR: AddressSanitizer: heap-buffer-overflow on address 0x602000000018 at pc 0x000104abcbbc\n\
        WRITE of size 21 at 0x602000000018 thread T0\n    \
        #0 0x000105112a34 in __asan_memcpy (libclang_rt.asan_osx_dynamic.dylib:arm64e+0x42a34)\n    \
        #1 0x000104abcbbc in copy_name (target:arm64+0x100000bbc)\n    \
        #2 0x000104abcd10 in parse (target:arm64+0x100000d10)\n\n";
    let panic = "thread 'main' (7001) panicked at order.rs:4:60:\n\
        called `Option::unwrap()` on a `None` value\n\
        stack backtrace:\n   \
        0: __rustc::rust_begin_unwind\n   \
        1: core::panicking::panic_fmt\n   \
        2: order::main\n";
    for (text, expected) in [
        (overflow, "heap-buffer-overflow at copy_name"),
        (panic, "panic at order.rs:4:60"),
    ] {
        let traces = read(text);
        let crash = main_crash(&traces).map(Trace::signature);
        assert_eq!(crash.as_deref(), Some(expected));
    }
}
