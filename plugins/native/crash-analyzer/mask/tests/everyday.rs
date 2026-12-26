//! Text as it really comes out of debuggers, logs and settings.

use pack_mask::{kinds_in, scan, Kind, Masker};

fn masked(text: &str) -> String {
    Masker::new().text(text)
}

/// Each line holds one private value, which is given again to check that nothing of it is left.
const PRIVATE: &[(&str, &str)] = &[
    ("password=hunter2", "hunter2"),
    ("password = my secret phrase", "secret phrase"),
    ("DB_PASSWORD='p@ss, w;rd'", "p@ss"),
    (
        r#"{"user": "mina", "password": "a\"b,c", "retries": 3}"#,
        "b,c",
    ),
    (
        r#"$1 = {id = 7, password = 0x555555556004 "hunter2", next = 0x0}"#,
        "hunter2",
    ),
    (
        r#"$1 = {password = "hunter2\000rest\000", '\000' <repeats 20 times>, id = 7}"#,
        "rest",
    ),
    ("Authorization: Bearer abcdef123456ghijkl", "abcdef123456"),
    ("authorization: Basic dXNlcjpwYXNzd29yZA==", "dXNlcj"),
    ("Cookie: session=abc; theme=dark", "abc"),
    ("curl --token abcd1234 http://localhost", "abcd1234"),
    ("mysql --password=qwer1234", "qwer1234"),
    ("postgres://admin:s3cr%40t@db.local:5432/app", "s3cr"),
    ("비밀번호: 한글암호12", "한글암호12"),
    ("관리자 비밀번호 = 가나다라", "가나다라"),
    ("인증번호는 다음과 같습니다. 인증번호: 482913", "482913"),
    ("주민등록번호 900101-1234567 입니다", "1234567"),
    ("고객 010-1234-5678로 연락", "1234"),
    ("고객번호 01012345678로 연락", "12345678"),
    ("+82 10-9876-5432", "9876"),
    ("02-123-4567", "123"),
    ("보낸 사람 김민아 <mina.kim@example.co.kr>에게", "mina.kim"),
    ("보낸 사람 김민아 <mina.kim@example.co.kr>에게", "김민아"),
    ("주문자 박서준, 010-1234-5678", "박서준"),
    ("From: Mina Kim <mina.kim@example.co.kr>", "Mina Kim"),
    ("card 4111 1111 1111 1111 declined", "4111"),
    ("ssn 078-05-1120", "078-05"),
    ("계좌번호: 110-234-567890", "567890"),
    ("panicked at /home/mina/app/src/main.rs:10", "mina"),
    ("/Users/박태수/Library/Logs/app.log", "박태수"),
    (r"C:\Users\Mina Kim\AppData\app.exe", "Mina Kim"),
    ("key sk-proj-abcdefghijklmnopqrstuvwxyz0123", "abcdefgh"),
    ("ghp_abcdefghijklmnopqrstuvwxyz0123456789", "abcdefgh"),
    ("AKIAIOSFODNN7EXAMPLE", "IOSFODNN"),
    (
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abcDEF123",
        "eyJzdWIi",
    ),
    ("bot123456789:AAFabcdefghijklmnopqrstuvwxyz012345", "AAFabc"),
    ("값 q7Zk2LmN9xWvT4bR8cYpD1sFgH6 을 읽음", "q7Zk2LmN"),
    ("client 203.0.113.77 connected", "203.0.113"),
    (
        "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nIBAAK\n-----END RSA PRIVATE KEY-----",
        "MIIEow",
    ),
    ("-----BEGIN PRIVATE KEY-----\nMIIEowcut off", "MIIEow"),
    ("DE89 3704 0044 0532 0130 00", "3704"),
    ("ALTER USER a IDENTIFIED BY 'tiger'", "tiger"),
];

#[test]
fn private_values_disappear() {
    for (line, value) in PRIVATE {
        assert!(line.contains(value), "the test itself is wrong: {line}");
        let masked = masked(line);
        assert!(!masked.contains(value), "{line} -> {masked}");
        assert!(masked.contains("[masked "), "{line} -> {masked}");
    }
}

#[test]
fn what_stands_around_them_stays() {
    assert_eq!(
        masked(r#"{"user": "u1", "password": "a\"b,c", "retries": 3}"#),
        r#"{"user": "u1", "password": [masked secret], "retries": 3}"#
    );
    assert_eq!(
        masked(r#"{id = 7, password = 0x5555 "hunter2", next = 0x0}"#),
        "{id = 7, password = [masked secret], next = 0x0}"
    );
    assert_eq!(
        masked("고객 010-1234-5678로 연락 부탁드립니다"),
        "고객 [masked phone]로 연락 부탁드립니다"
    );
    assert_eq!(masked("연락처 010-1234-5678"), "연락처 [masked phone]");
    assert_eq!(
        masked("at /home/mina/app/main.rs:10"),
        "at /home/[masked person]/app/main.rs:10"
    );
}

#[test]
fn ordinary_crash_text_is_left_alone() {
    for line in [
        "thread 'main' panicked at src/main.rs:42:17:",
        "index out of bounds: the len is 3 but the index is 7",
        "#1  0x00005555555551a9 in parse_header (buf=0x7ffe0a10, len=128) at parse.c:88",
        "_ZN4core9panicking18panic_bounds_check17h0123456789abcdefE",
        "Exception in thread \"main\" java.lang.NullPointerException: Cannot invoke \"String.length()\"",
        "SIGSEGV (Address boundary error), code 139",
        "build id 3f786850e387550fdab836ed7e6dc881de23001b",
        "7f1c2a3b-4d5e-6f70-8192-a3b4c5d6e7f8",
        "합계 = 1234567890123",
        "std::collections::hash_map::HashMap<alloc::string::String, core::option::Option<u32>>",
        "2026-12-24T08:01:52.123456Z",
        "/usr/lib/x86_64-linux-gnu/libc.so.6",
        "token_count = 128, password_len = 8",
        "listening on 127.0.0.1:8080 and 192.168.0.12",
        "libfoo 5.15.0.0",
        "주문 번호: 20261224-0001",
        "File \"/app/main.py\", line 10, in handler",
        "crate::lexer::Token::Ident",
    ] {
        assert_eq!(masked(line), line);
    }
}

#[test]
fn a_hidden_value_stays_hidden_everywhere_else() {
    let mut masker = Masker::new();
    assert_eq!(
        masker.named("db_password", "\"긴비밀번호123\""),
        "[masked secret]"
    );
    let later = masker.text("connect(\"긴비밀번호123\") failed; retry 긴비밀번호123");
    assert!(!later.contains("긴비밀번호"), "{later}");
    masker.learn("correct horse", Kind::Secret);
    for copy in [
        "Y29ycmVjdCBob3JzZQ==",
        "correct%20horse",
        "636f727265637420686f727365",
    ] {
        assert!(masker.text(copy).starts_with("[masked secret]"), "{copy}");
    }
    assert_eq!(masker.named("token_count", "5"), "5");
    assert_eq!(masker.named("password", "0x0"), "0x0");
    assert!(masker.total() >= 5);
}

#[test]
fn a_short_secret_does_not_cut_up_other_words() {
    let mut masker = Masker::new();
    masker.named("password", "test");
    assert_eq!(
        masker.text("latest_test_run uses test"),
        "latest_test_run uses [masked secret]"
    );
}

#[test]
fn memory_is_scanned_in_both_widths() {
    let mut memory = vec![0_u8; 64];
    memory.extend(b"password=hunter2\0\0\0");
    memory.extend(
        "연락처 010-1234-5678"
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    memory.extend([0; 32]);
    let found = scan(&memory);
    assert_eq!(found.get(&Kind::Secret), Some(&1));
    assert_eq!(found.get(&Kind::Phone), Some(&1));
    assert!(scan(&[0; 4096]).is_empty());
}

#[test]
fn kinds_are_told_without_changing_the_text() {
    let kinds = kinds_in("mina@example.com / 010-1234-5678");
    assert!(kinds.contains(&Kind::Email) && kinds.contains(&Kind::Phone));
}

#[test]
fn long_text_is_quick() {
    let line = "#12 0x00005555 in handler (request=0x7ffe, count=12) at src/server/handler.c:120\n";
    let text = line.repeat(20_000);
    let started = std::time::Instant::now();
    assert_eq!(masked(&text).len(), text.len());
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
