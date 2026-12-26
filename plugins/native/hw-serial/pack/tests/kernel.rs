//! The pack against a USB serial device of the Linux kernel. A gadget of the kernel plays the
//! device, `usbip` plugs it in, and the driver of real adapters (`cdc_acm`) serves the port. It
//! needs root, so these tests run only where CI sets the device up and names both ends.
#![cfg(target_os = "linux")]

use std::cell::Cell;
use std::path::Path;
use std::process::Command;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hw_serial_pack::port::{Line, Ports, Settings, SystemPorts};
use hw_serial_pack::{unix, HwSerial};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::json;

type Checked = Result<(), Box<dyn std::error::Error>>;

thread_local! {
    static OPENED: Cell<usize> = const { Cell::new(0) };
}

/// The ports of the system, counted.
#[derive(Default)]
struct Counted;

impl Ports for Counted {
    fn open(&self, name: &str, settings: &Settings) -> PackResult<Box<dyn Line>> {
        OPENED.set(OPENED.get() + 1);
        SystemPorts.open(name, settings)
    }
}

type Tested = HwSerial<Counted>;

fn named(variable: &str) -> String {
    std::env::var(variable).unwrap_or_else(|_| panic!("{variable} names the port"))
}

fn port() -> String {
    named("LATTICE_SERIAL_PORT")
}

/// The end of the gadget, which plays the device.
fn device() -> PackResult<unix::UnixLine> {
    unix::open(
        Path::new(&named("LATTICE_SERIAL_DEVICE")),
        &Settings::default(),
    )
}

/// Answers every line, until `count` lines came or nothing came for a while.
fn answering(count: usize) -> PackResult<JoinHandle<Vec<Vec<u8>>>> {
    let mut device = device()?;
    Ok(std::thread::spawn(move || {
        let (mut lines, mut line) = (Vec::new(), Vec::new());
        let mut buffer = [0; 256];
        let quiet = Instant::now() + Duration::from_secs(10);
        while lines.len() < count && Instant::now() < quiet {
            let Ok(read) = device.read(&mut buffer, Duration::from_millis(100)) else {
                break;
            };
            for byte in &buffer[..read] {
                line.push(*byte);
                if *byte == b'\n' {
                    let answer = [b"+".as_slice(), &line].concat();
                    drop(device.write(&answer, Duration::from_secs(1)));
                    lines.push(std::mem::take(&mut line));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        lines
    }))
}

#[test]
#[ignore = "needs a USB serial device of the kernel"]
fn frames_go_through_the_driver_of_real_adapters() -> Checked {
    let port = port();
    let refusing = MemoryHost::for_pack::<Tested>()?.refusing();
    let frames = json!([{"text": "RESET", "ending": "lf"}]);
    let refused = refusing.run::<Tested>("send", json!({"port": port, "frames": frames}));
    assert_eq!(
        refused.err().map(|error| error.code),
        Some(ErrorCode::Denied)
    );
    assert_eq!(OPENED.get(), 0, "a refused port is never opened");
    let device = answering(2)?;
    let host = MemoryHost::for_pack::<Tested>()?;
    let began = Instant::now();
    let done = host.run::<Tested>(
        "send",
        json!({"port": port, "baud": 115_200, "frames": [
            {"text": "온도 읽기", "ending": "lf", "reply_ms": 3_000, "reply_ends": "0a"},
            {"hex": "01 03 00 ff 0a", "reply_ms": 3_000, "reply_bytes": 6},
        ]}),
    )?;
    let took = began.elapsed();
    let lines = device.join().unwrap_or_default();
    assert_eq!(lines, ["온도 읽기\n".as_bytes(), &[1, 3, 0, 255, 10]]);
    let exchanges = &done.output["exchanges"];
    assert_eq!(exchanges[0]["reply"]["text"], "+온도 읽기\n", "{done:?}");
    assert_eq!(exchanges[1]["reply"]["hex"], "2b 01 03 00 ff 0a");
    assert_eq!(OPENED.get(), 1);
    assert_eq!(host.authorized().len(), 1);
    let said = format!("two frames and their answers through the driver in {took:?}\n");
    std::io::Write::write_all(&mut std::io::stdout(), said.as_bytes())?;
    Ok(())
}

/// Unplugs the device, so its name keeps it after the others, which run one at a time in order.
#[test]
#[ignore = "needs a USB serial device of the kernel"]
fn then_a_port_in_use_is_refused_and_an_unplugged_device_is_told() -> Checked {
    let port = port();
    let held = unix::open(Path::new(&port), &Settings::default())?;
    let host = MemoryHost::for_pack::<Tested>()?;
    let input = json!({"port": port, "frames": [{"text": "a"}]});
    let busy = host.run::<Tested>("send", input).err();
    assert_eq!(busy.map(|error| error.code), Some(ErrorCode::Conflict));
    drop(held);
    let unplug = named("LATTICE_SERIAL_UNPLUG");
    let unplugging = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        Command::new("sh").args(["-c", &unplug]).status()
    });
    let heard = host.run::<Tested>("listen", json!({"port": port, "seconds": 5}));
    assert!(unplugging
        .join()
        .is_ok_and(|status| status.is_ok_and(|status| status.success())));
    let told = heard.err().map(|error| (error.code, error.message));
    assert_eq!(
        told,
        Some((ErrorCode::Unavailable, "the device was unplugged".into())),
    );
    let gone = host.run::<Tested>("send", json!({"port": port, "frames": [{"text": "a"}]}));
    assert_eq!(
        gone.err().map(|error| error.code),
        Some(ErrorCode::NotFound)
    );
    Ok(())
}
