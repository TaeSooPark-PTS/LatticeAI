//! Reading on a display that the kernel itself presents, through the same path as one on a cable.
#![cfg(target_os = "linux")]

use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use braille_adapter_pack::cell::shown;
use braille_adapter_pack::BrailleAdapter;
use lattice_pack_sdk::testing::MemoryHost;
use serde_json::json;

const CELLS: u8 = 8;
const NAME: &str = "Lattice test display";
const SOON: Duration = Duration::from_secs(10);
const TURNS: usize = 100;

const DESTROY: u32 = 1;
const OUTPUT: u32 = 6;
const GET_REPORT: u32 = 9;
const GET_REPORT_REPLY: u32 = 10;
const CREATE: u32 = 11;
const INPUT: u32 = 12;
const REPORT_ROOM: usize = 4_096;

type Done<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// The same display as in the tests with one in memory.
fn descriptor() -> Vec<u8> {
    let mut bytes = vec![
        0x05, 0x41, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x02, 0x09, 0x02, 0xa1, 0x02, 0x15, 0x00, 0x26,
        0xff, 0x00, 0x75, 0x08, 0x95, CELLS, 0x09, 0x03, 0x91, 0x02, 0xc0,
    ];
    bytes.extend([
        0x85, 0x01, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x1a, 0x1a, 0x02, 0x2a, 0x1b, 0x02, 0x81,
        0x02, 0x95, 0x06, 0x81, 0x03, 0x0a, 0xfa, 0x00, 0xa1, 0x02, 0x95, CELLS, 0x0a, 0x00, 0x01,
        0x81, 0x02, 0xc0, 0xc0,
    ]);
    bytes
}

/// A display that lives as long as this value.
struct Display(File);

impl Display {
    fn plug_in() -> Done<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/uhid")?;
        let description = descriptor();
        let mut event = CREATE.to_le_bytes().to_vec();
        for (text, room) in [(NAME, 128), ("", 64), ("", 64)] {
            let mut field = text.as_bytes().to_vec();
            field.resize(room, 0);
            event.extend(field);
        }
        event.extend(u16::try_from(description.len())?.to_le_bytes());
        event.extend(3_u16.to_le_bytes());
        for number in [0x1209_u32, 0x0001, 1, 0] {
            event.extend(number.to_le_bytes());
        }
        event.extend(description);
        file.write_all(&event)?;
        Ok(Self(file))
    }

    fn press(&mut self, pan: u8) -> std::io::Result<()> {
        let report = [1, pan, 0];
        let mut event = INPUT.to_le_bytes().to_vec();
        event.extend((report.len() as u16).to_le_bytes());
        event.extend(report);
        self.0.write_all(&event)
    }

    /// The cells as they arrive at the display.
    fn cells(&self) -> std::io::Result<Receiver<(Instant, String)>> {
        let mut file = self.0.try_clone()?;
        let (send, seen) = channel();
        thread::spawn(move || {
            let mut event = vec![0; 2 * REPORT_ROOM];
            while let Ok(length) = file.read(&mut event) {
                let now = Instant::now();
                let (Some(kind), true) = (event.first_chunk().copied(), length >= 4) else {
                    return;
                };
                match u32::from_le_bytes(kind) {
                    OUTPUT => {
                        let size = usize::from(event[4 + REPORT_ROOM])
                            + 256 * usize::from(event[5 + REPORT_ROOM]);
                        if size == 1 + usize::from(CELLS) && event[4] == 2 {
                            let cells = shown(&event[5..4 + size]);
                            if send.send((now, cells)).is_err() {
                                return;
                            }
                        }
                    }
                    GET_REPORT => {
                        let mut reply = GET_REPORT_REPLY.to_le_bytes().to_vec();
                        reply.extend(&event[4..8]);
                        reply.extend([5, 0, 0, 0]);
                        if file.write_all(&reply).is_err() {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        });
        Ok(seen)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.0.write_all(&DESTROY.to_le_bytes());
    }
}

/// The name under which the kernel offers the display.
fn path() -> Done<String> {
    let until = Instant::now() + SOON;
    while Instant::now() < until {
        for entry in fs::read_dir("/sys/class/hidraw")?.flatten() {
            let about = fs::read_to_string(entry.path().join("device/uevent")).unwrap_or_default();
            let path = format!("/dev/{}", entry.file_name().to_string_lossy());
            if about.contains(NAME) && fs::exists(&path)? {
                return Ok(path);
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err("the kernel offers no display".into())
}

/// Turns to the second line and back, and tells how long the cells took each time.
fn turn_pages(
    display: &mut Display,
    cells: &Receiver<(Instant, String)>,
) -> Done<(Vec<Duration>, Vec<String>)> {
    let (_, first) = cells.recv_timeout(SOON)?;
    let (mut times, mut seen) = (Vec::new(), vec![first]);
    for turn in 0..=TURNS {
        let pressed = Instant::now();
        display.press(if turn % 2 == 0 { 2 } else { 1 })?;
        let (arrived, line) = cells.recv_timeout(SOON)?;
        times.push(arrived.duration_since(pressed));
        seen.push(line);
        display.press(0)?;
    }
    display.press(2)?;
    seen.push(cells.recv_timeout(SOON)?.1);
    let more = cells.recv_timeout(Duration::from_millis(200));
    assert_eq!(more, Err(RecvTimeoutError::Timeout));
    Ok((times, seen))
}

#[test]
#[ignore = "makes a HID device, which needs /dev/uhid and administrator rights"]
fn a_display_of_the_kernel_shows_the_text_and_turns_its_pages() -> Done<()> {
    let mut display = Display::plug_in()?;
    let path = path()?;
    let cells = display.cells()?;
    let reader = thread::spawn(move || turn_pages(&mut display, &cells));
    let host = MemoryHost::for_pack::<BrailleAdapter>()?;
    let input = json!({"device": path, "text": "나이 사이 다음", "seconds": 60});
    let output = host.run::<BrailleAdapter>("read", input)?.output;
    let (mut times, seen) = reader.join().map_err(|_| "the reader fell over")??;
    assert_eq!(
        (&output["finished"], &output["cells"]),
        (&json!(true), &json!(8))
    );
    assert_eq!(seen[0], "⠉⠣⠕⠀⠇⠕⠀⠀");
    assert_eq!(seen[1], "⠊⠣⠪⠢⠀⠀⠀⠀");
    assert_eq!(seen[2], seen[0]);
    assert_eq!(seen.last().map(String::as_str), Some("⠀⠀⠀⠀⠀⠀⠀⠀"));
    times.sort();
    let slowest = times[times.len() - 1];
    eprintln!(
        "from a key to new cells: median {:?}, slowest {slowest:?}",
        times[times.len() / 2]
    );
    assert!(slowest < Duration::from_millis(50), "{slowest:?}");
    assert_eq!(host.authorized().len(), 1);
    Ok(())
}

#[test]
#[ignore = "makes a HID device, which needs /dev/uhid and administrator rights"]
fn a_display_that_is_unplugged_ends_the_reading() -> Done<()> {
    let display = Display::plug_in()?;
    let path = path()?;
    let cells = display.cells()?;
    let person = thread::spawn(move || {
        let first = cells.recv_timeout(SOON);
        drop(display);
        first.is_ok()
    });
    let host = MemoryHost::for_pack::<BrailleAdapter>()?;
    let began = Instant::now();
    let input = json!({"device": path, "text": "나이 사이 다음", "seconds": 60});
    assert!(host.run::<BrailleAdapter>("read", input).is_err());
    assert!(began.elapsed() < Duration::from_secs(15));
    assert!(person.join().map_err(|_| "the person fell over")?);
    Ok(())
}
