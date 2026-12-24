//! Reading on displays that exist only in memory.

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::time::Duration;

use braille_adapter_pack::cell::shown;
use braille_adapter_pack::device::{Device, Devices};
use braille_adapter_pack::layout::{Key, Layout};
use braille_adapter_pack::BrailleAdapter;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Pack, PackError, PackResult};
use serde_json::{json, Value};

const PAN_LEFT: u8 = 1;
const PAN_RIGHT: u8 = 2;

/// A display with cells in report 2, and in report 1 two pan keys and one key over each cell.
fn descriptor(cells: u8) -> Vec<u8> {
    let mut bytes = vec![
        0x05, 0x41, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x02, 0x09, 0x02, 0xa1, 0x02, 0x15, 0x00, 0x26,
        0xff, 0x00, 0x75, 0x08, 0x95, cells, 0x09, 0x03, 0x91, 0x02, 0xc0,
    ];
    bytes.extend([
        0x85, 0x01, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x1a, 0x1a, 0x02, 0x2a, 0x1b, 0x02, 0x81,
        0x02, 0x95, 0x06, 0x81, 0x03, 0x0a, 0xfa, 0x00, 0xa1, 0x02, 0x95, cells, 0x0a, 0x00, 0x01,
        0x81, 0x02, 0xc0, 0xc0,
    ]);
    bytes
}

fn keys(pan: u8, cells: u32) -> Vec<u8> {
    let mut report = vec![1, pan];
    report.extend(cells.to_le_bytes());
    report
}

thread_local! {
    static KEYS: RefCell<VecDeque<Vec<u8>>> = const { RefCell::new(VecDeque::new()) };
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static DESCRIPTOR: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct Fake;

impl Device for Fake {
    fn descriptor(&mut self) -> PackResult<Vec<u8>> {
        Ok(DESCRIPTOR.with_borrow(Clone::clone))
    }

    fn write(&mut self, report: &[u8]) -> PackResult<()> {
        assert_eq!(report[0], 2);
        SEEN.with_borrow_mut(|seen| seen.push(shown(&report[1..])));
        Ok(())
    }

    fn read(&mut self, wait: Duration) -> PackResult<Vec<u8>> {
        let next = KEYS.with_borrow_mut(VecDeque::pop_front);
        if next.is_none() {
            std::thread::sleep(wait);
        }
        Ok(next.unwrap_or_default())
    }
}

#[derive(Default)]
struct Fakes;

impl Devices for Fakes {
    fn open(&self, path: &str) -> PackResult<Box<dyn Device>> {
        OPENED.with_borrow_mut(|opened| opened.push(path.into()));
        Ok(Box::new(Fake))
    }
}

type Shown = BrailleAdapter<Fakes>;

fn prepare(cells: u8, presses: &[Vec<u8>]) {
    DESCRIPTOR.set(descriptor(cells));
    KEYS.set(presses.iter().cloned().collect());
    SEEN.take();
    OPENED.take();
}

fn read(host: &MemoryHost, text: &str, seconds: u64) -> PackResult<Value> {
    let input = json!({"device": "/dev/hidraw7", "text": text, "seconds": seconds});
    host.run::<Shown>("read", input)
        .map(|outcome| outcome.output)
}

fn refused<T>(result: PackResult<T>) -> PackError {
    match result {
        Ok(_) => PackError::internal("it was accepted"),
        Err(error) => error,
    }
}

#[test]
fn keys_move_through_the_text() -> PackResult<()> {
    let up = keys(0, 0);
    prepare(
        8,
        &[
            keys(PAN_RIGHT, 0),
            keys(PAN_RIGHT, 0),
            up.clone(),
            keys(PAN_RIGHT, 0),
            up.clone(),
            keys(PAN_LEFT, 0),
            up.clone(),
            keys(0, 0b10),
            up.clone(),
            keys(PAN_RIGHT, 0),
            up,
            keys(PAN_RIGHT, 0),
        ],
    );
    let host = MemoryHost::for_pack::<Shown>()?;
    let output = read(&host, "나이 사이 다음", 20)?;
    assert_eq!(output["finished"], true);
    assert_eq!(output["cells"], 8);
    let seen = SEEN.take();
    assert_eq!(seen.first().map(String::as_str), Some("⠉⠣⠕⠀⠇⠕⠀⠀"));
    assert_eq!(seen.get(1).map(String::as_str), Some("⠊⠣⠪⠢⠀⠀⠀⠀"));
    assert_eq!(seen.last().map(String::as_str), Some("⠀⠀⠀⠀⠀⠀⠀⠀"));
    assert_eq!(OPENED.take(), ["/dev/hidraw7"]);
    assert_eq!(host.authorized().len(), 1);
    Ok(())
}

#[test]
fn the_key_over_a_cell_names_the_character() -> PackResult<()> {
    prepare(
        20,
        &[
            keys(0, 1 << 4),
            keys(0, 0),
            keys(0, 1 << 19),
            keys(PAN_RIGHT, 0),
        ],
    );
    let host = MemoryHost::for_pack::<Shown>()?;
    read(&host, "나이 사이", 20)?;
    let events: Vec<Value> = host.events().iter().map(|event| json!(event)).collect();
    let text = json!(events).to_string();
    assert!(
        text.contains("\"cell\":4") && text.contains("\"character\":3"),
        "{text}"
    );
    assert!(
        text.contains("\"cell\":19") && text.contains("\"character\":null"),
        "{text}"
    );
    Ok(())
}

/// New cells follow a key within 50 ms, also at the end of the longest text.
#[test]
fn cells_follow_keys_quickly() -> PackResult<()> {
    let presses: Vec<Vec<u8>> = (0..400)
        .flat_map(|_| [keys(PAN_RIGHT, 0), keys(0, 0)])
        .collect();
    prepare(40, &presses);
    let host = MemoryHost::for_pack::<Shown>()?;
    let text = "점자 디스플레이로 긴 글을 읽습니다. ".repeat(2_380);
    let text: String = text.chars().take(50_000).collect();
    let began = std::time::Instant::now();
    let output = read(&host, &text, 1)?;
    let slowest = output["slowest_ms"].as_f64().unwrap_or(f64::MAX);
    eprintln!("slowest {slowest} ms, whole run {:?}", began.elapsed());
    assert!(slowest < 50.0, "{slowest}");
    assert_eq!(SEEN.take().len(), 402);
    Ok(())
}

#[test]
fn nothing_is_opened_without_the_approval() -> PackResult<()> {
    prepare(8, &[]);
    let host = MemoryHost::for_pack::<Shown>()?.refusing();
    assert_eq!(refused(read(&host, "안녕", 1)).code, ErrorCode::Denied);
    assert!(OPENED.take().is_empty());
    let host = MemoryHost::for_pack::<Shown>()?;
    for path in [
        "/dev/hidraw*",
        "/dev/hidraw",
        "/dev/input/event0",
        "DevSrvsID:1 ",
        "../dev/hidraw0",
    ] {
        let result = host.run::<Shown>("read", json!({"device": path, "text": "a"}));
        assert_eq!(refused(result).code, ErrorCode::InvalidInput, "{path}");
    }
    assert!(host.authorized().is_empty() && OPENED.take().is_empty());
    Ok(())
}

#[test]
fn other_devices_get_nothing() -> PackResult<()> {
    let keyboard = [
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x95, 0x05, 0x75,
        0x01, 0x91, 0x02, 0xc0,
    ];
    let whole = descriptor(8);
    let mut refusals = vec![keyboard.to_vec(), Vec::new()];
    refusals.push(whole[..20].to_vec());
    for descriptor in refusals {
        prepare(8, &[]);
        DESCRIPTOR.set(descriptor);
        let host = MemoryHost::for_pack::<Shown>()?;
        assert_eq!(refused(read(&host, "안녕", 1)).code, ErrorCode::Unsupported);
        assert!(SEEN.take().is_empty());
    }
    Ok(())
}

#[test]
fn a_stopped_run_clears_the_display() -> PackResult<()> {
    prepare(8, &[]);
    let host = MemoryHost::for_pack::<Shown>()?;
    host.cancel();
    assert_eq!(refused(read(&host, "안녕", 30)).code, ErrorCode::Cancelled);
    assert_eq!(SEEN.take().last().map(String::as_str), Some("⠀⠀⠀⠀⠀⠀⠀⠀"));
    Ok(())
}

/// Damaged descriptions never make the reader fail in another way than with an error.
#[test]
fn damaged_descriptions_are_survived() -> PackResult<()> {
    let whole = descriptor(8);
    let mut state = 7_u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize
    };
    for _ in 0..20_000 {
        let mut bytes = whole.clone();
        for _ in 0..1 + next() % 4 {
            let place = next() % bytes.len();
            bytes[place] = next() as u8;
        }
        if let Ok(layout) = Layout::read(&bytes) {
            assert!(layout.width() > 0);
            layout.write(&[&[255; 4]]);
            layout.pressed(&keys(3, 5), &mut BTreeSet::new());
        }
    }
    Ok(())
}

/// Some displays send a list of pressed keys instead of one bit for each.
#[test]
fn lists_of_keys_are_read() -> PackResult<()> {
    let mut bytes = vec![
        0x05, 0x41, 0x09, 0x01, 0xa1, 0x01, 0x75, 0x08, 0x95, 0x04, 0x09, 0x03, 0x91, 0x02,
    ];
    bytes.extend([
        0x15, 0x01, 0x25, 0x02, 0x95, 0x02, 0x1a, 0x1a, 0x02, 0x2a, 0x1b, 0x02, 0x81, 0x00, 0xc0,
    ]);
    let layout = Layout::read(&bytes)?;
    let mut down = BTreeSet::new();
    assert_eq!(layout.pressed(&[2, 0], &mut down), [Key::Forward]);
    assert_eq!(layout.pressed(&[2, 1], &mut down), [Key::Back]);
    assert!(layout.pressed(&[0, 0], &mut down).is_empty());
    assert!(down.is_empty());
    assert_eq!(layout.write(&[&[1, 2]]), [vec![0, 1, 2, 0, 0]]);
    Ok(())
}

/// The pack chooses no display by itself: names of attached devices are never used.
#[test]
fn only_the_named_display_is_opened() {
    let source = include_str!("../src/device.rs");
    for word in [
        "device_list",
        "open_serial",
        ".open(",
        "open_device",
        "read_dir",
    ] {
        assert!(!source.contains(word), "{word}");
    }
    assert_eq!(source.matches("open_path(").count(), 1);
    assert!(Shown::MANIFEST.contains("device.open"));
}
