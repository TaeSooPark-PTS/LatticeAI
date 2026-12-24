//! The pack against a pseudo-terminal: one end is the port, the other end plays the device.
#![cfg(unix)]

use std::cell::RefCell;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hw_serial_pack::port::{Line, Ports, Settings};
use hw_serial_pack::{unix, HwSerial};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Outcome, PackError, PackResult};
use serde_json::{json, Value};

const PORT: &str = "/dev/cu.usbserial-test";

thread_local! {
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static PLACE: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
}

/// Opens the pseudo-terminal of the test under the name of a port, and counts.
#[derive(Default)]
struct Counted;

impl Ports for Counted {
    fn open(&self, name: &str, settings: &Settings) -> PackResult<Box<dyn Line>> {
        OPENED.with_borrow_mut(|opened| opened.push(name.into()));
        let path = PLACE.with_borrow(Clone::clone);
        unix::open(&path, settings).map(|line| Box::new(line) as Box<dyn Line>)
    }
}

type Tested = HwSerial<Counted>;

fn opened() -> usize {
    OPENED.with_borrow(Vec::len)
}

/// The end of the device.
fn device() -> std::io::Result<File> {
    let (mut master, mut slave) = (0, 0);
    let mut name = [0; 128];
    // SAFETY: both numbers and the name have room, and the two last arguments may be null.
    let answer = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            name.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if answer != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the call wrote a terminated name.
    let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    let path = PathBuf::from(path.to_string_lossy().into_owned());
    PLACE.with_borrow_mut(|place| *place = path);
    // SAFETY: the number belongs to the open end of the terminal, and nothing else owns it.
    Ok(unsafe { File::from_raw_fd(master) })
}

/// Answers every frame that ends with a line break, until the port has sent `count` of them.
fn answering(mut device: File, count: usize) -> std::thread::JoinHandle<Vec<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut lines = Vec::new();
        let mut line = Vec::new();
        let mut byte = [0];
        while lines.len() < count && device.read_exact(&mut byte).is_ok() {
            line.push(byte[0]);
            if byte[0] == b'\n' {
                let answer = [b"+".as_slice(), &line].concat();
                drop(device.write_all(&answer));
                lines.push(std::mem::take(&mut line));
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        lines
    })
}

fn host() -> PackResult<MemoryHost> {
    MemoryHost::for_pack::<Tested>()
}

fn refused(result: PackResult<Outcome>) -> PackError {
    match result {
        Err(error) => error,
        Ok(outcome) => panic!("it was not refused: {}", outcome.output),
    }
}

#[test]
fn approved_frames_arrive_exactly_and_are_logged() -> Result<(), Box<dyn std::error::Error>> {
    let device = answering(device()?, 2);
    let host = host()?;
    let done = host.run::<Tested>(
        "send",
        json!({"port": PORT, "baud": 115_200, "frames": [
            {"text": "온도 읽기", "ending": "crlf", "reply_ms": 2_000, "reply_ends": "0a"},
            {"hex": "01 03 00 ff 0a", "reply_ms": 2_000, "reply_bytes": 6},
        ]}),
    )?;
    let lines = device.join().unwrap_or_default();
    assert_eq!(lines, ["온도 읽기\r\n".as_bytes(), &[1, 3, 0, 255, 10]]);
    let exchanges = &done.output["exchanges"];
    assert_eq!(exchanges[0]["reply"]["text"], "+온도 읽기\r\n");
    assert_eq!(exchanges[0]["complete"], true);
    assert_eq!(exchanges[1]["reply"]["hex"], "2b 01 03 00 ff 0a");
    assert_eq!(exchanges[1]["reply"].get("text"), None);
    assert_eq!(opened(), 1);
    let asked = host.authorized();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].kind, "device.open");
    assert!(asked[0].summary.contains("다시 시작"));
    assert_eq!(asked[0].payload["port"], PORT);
    assert_eq!(asked[0].payload["frames"][1]["hex"], "01 03 00 ff 0a");
    let log = host.run::<Tested>("log", json!({}))?;
    assert_eq!(log.output["entries"][0]["hex"], "01 03 00 ff 0a");
    assert_eq!(log.output["entries"][1]["state"], "sent");
    assert_eq!(log.output["entries"][1]["grant"], "grant-1");
    assert_eq!(opened(), 1, "the log opens nothing");
    Ok(())
}

#[test]
fn nothing_opens_without_an_approval() -> Result<(), Box<dyn std::error::Error>> {
    let _device = device()?;
    let refusing = host()?.refusing();
    let frames = json!([{"text": "RESET"}]);
    for (action, input) in [
        ("send", json!({"port": PORT, "frames": frames})),
        ("listen", json!({"port": PORT})),
    ] {
        let error = refused(refusing.run::<Tested>(action, input));
        assert_eq!(error.code, ErrorCode::Denied);
    }
    let host = host()?;
    let wrong: [Value; 7] = [
        json!({"port": "/dev/ttys001", "frames": frames}),
        json!({"port": "/dev/cu.*", "frames": frames}),
        json!({"port": PORT, "frames": [{"hex": "0"}]}),
        json!({"port": PORT, "frames": [{"hex": "00", "text": "a"}]}),
        json!({"port": PORT, "frames": [{}]}),
        json!({"port": PORT, "frames": []}),
        json!({"frames": frames}),
    ];
    for input in wrong {
        let error = refused(host.run::<Tested>("send", input.clone()));
        assert_eq!(error.code, ErrorCode::InvalidInput, "{input}");
    }
    assert!(
        host.authorized().is_empty(),
        "nobody is asked about a mistake"
    );
    let mut late = host.request("send", json!({"port": PORT, "frames": frames}));
    late.now_ms += 120_000;
    let result = lattice_pack_sdk::Pack::invoke(&mut Tested::default(), &host, &late);
    assert_eq!(refused(result).code, ErrorCode::Denied, "an old approval");
    assert_eq!(opened(), 0);
    Ok(())
}

#[test]
fn frames_keep_their_distance_and_a_minute_has_a_limit() -> Result<(), Box<dyn std::error::Error>> {
    let device = answering(device()?, 5);
    let host = host()?;
    let frames = vec![json!({"text": "가", "ending": "lf"}); 5];
    let began = Instant::now();
    host.run::<Tested>(
        "send",
        json!({"port": PORT, "baud": 9_600, "gap_ms": 80, "frames": frames}),
    )?;
    assert!(began.elapsed() >= Duration::from_millis(5 * 80));
    assert_eq!(device.join().unwrap_or_default().len(), 5);
    let _next = crate::device()?;
    let counter = br#"{"next":7,"minute_began_ms":1798761600000,"in_minute":300}"#;
    let busy = crate::host()?.record("counter", counter);
    let error = refused(busy.run::<Tested>("send", json!({"port": PORT, "frames": frames})));
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(busy.stored("sent/000000000007"), None);
    Ok(())
}

#[test]
fn listening_never_sends() -> Result<(), Box<dyn std::error::Error>> {
    let mut device = device()?;
    let speaking = std::thread::spawn(move || {
        for number in 0..5 {
            std::thread::sleep(Duration::from_millis(60));
            drop(device.write_all(format!("온도 2{number}.5\n").as_bytes()));
        }
        std::thread::sleep(Duration::from_millis(1_200));
    });
    let host = host()?;
    let done = host.run::<Tested>("listen", json!({"port": PORT, "seconds": 1}))?;
    let text = done.output["heard"]["text"].as_str().unwrap_or_default();
    assert_eq!(text.lines().count(), 5, "{text}");
    assert_eq!(done.output["full"], false);
    assert!(!host.events().is_empty());
    assert_eq!(host.stored("counter"), None);
    drop(speaking.join());
    Ok(())
}

#[test]
fn a_busy_or_missing_port_is_named() -> Result<(), Box<dyn std::error::Error>> {
    let device = device()?;
    let path = PLACE.with_borrow(Clone::clone);
    let first = unix::open(&path, &Settings::default())?;
    let input = json!({"port": PORT, "frames": [{"text": "a"}]});
    let error = refused(host()?.run::<Tested>("send", input.clone()));
    assert_eq!(error.code, ErrorCode::Conflict, "{error}");
    drop(first);
    drop(device);
    PLACE.with_borrow_mut(|place| *place = PathBuf::from("/dev/cu.no-such-port"));
    let error = refused(host()?.run::<Tested>("send", input.clone()));
    assert_eq!(error.code, ErrorCode::NotFound, "{error}");
    PLACE.with_borrow_mut(|place| *place = PathBuf::from(env!("CARGO_MANIFEST_PATH")));
    let error = refused(host()?.run::<Tested>("send", input));
    assert_eq!(error.code, ErrorCode::InvalidInput, "{error}");
    Ok(())
}

#[test]
fn the_log_keeps_the_newest_frames() -> PackResult<()> {
    let host = host()?;
    for number in 0..7_u64 {
        let now = 1_000_000 * number;
        let mut entry = hw_serial_pack::journal::begin(&host, now, PORT, "g", "00".into())?;
        hw_serial_pack::journal::finish(&host, &mut entry, "sent")?;
    }
    let page = host.run::<Tested>("log", json!({"limit": 3}))?;
    let numbers = |page: &Outcome| -> Vec<u64> {
        let entries = page.output["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        entries
            .iter()
            .filter_map(|entry| entry["number"].as_u64())
            .collect()
    };
    assert_eq!(numbers(&page), [6, 5, 4]);
    let page = host.run::<Tested>("log", json!({"limit": 3, "before": 2}))?;
    assert_eq!(numbers(&page), [1, 0]);
    let counter = br#"{"next":5000,"minute_began_ms":0,"in_minute":0}"#;
    let full = crate::host()?
        .record("counter", counter)
        .record("sent/000000000000", b"old");
    hw_serial_pack::journal::begin(&full, 9_000_000, PORT, "g", "00".into())?;
    assert_eq!(full.stored("sent/000000000000"), None);
    Ok(())
}

/// Nothing in this pack can list the ports of a computer.
#[test]
fn the_sources_never_look_for_ports() {
    for source in [
        include_str!("../src/lib.rs"),
        include_str!("../src/port.rs"),
        include_str!("../src/unix.rs"),
    ] {
        for word in [
            "read_dir",
            "opendir",
            "glob",
            "IOServiceMatching",
            "Command::new",
        ] {
            assert!(!source.contains(word), "{word}");
        }
    }
}
