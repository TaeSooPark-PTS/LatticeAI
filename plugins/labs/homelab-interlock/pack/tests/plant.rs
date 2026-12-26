//! The pack against a simulated plant: a machine, the relay of its emergency stop, and the person
//! who presses it. Each port is a pseudo-terminal.
#![cfg(unix)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::Duration;

use homelab_interlock_pack::relay::answer;
use homelab_interlock_pack::setup::PROOF_MS;
use homelab_interlock_pack::HomelabInterlock;
use hw_serial_pack::port::{Line, Ports, Settings};
use hw_serial_pack::unix;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Outcome, Pack, PackError, PackResult};
use serde_json::{json, Value};

const PORT: &str = "/dev/ttyUSB71";
const DEVICE: &str = "/dev/ttyUSB72";

thread_local! {
    static PLACES: RefCell<BTreeMap<String, PathBuf>> = const { RefCell::new(BTreeMap::new()) };
}

#[derive(Default)]
struct Simulated;

impl Ports for Simulated {
    fn open(&self, name: &str, settings: &Settings) -> PackResult<Box<dyn Line>> {
        let path = PLACES
            .with_borrow(|places| places.get(name).cloned())
            .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such port"))?;
        unix::open(&path, settings).map(|line| Box::new(line) as Box<dyn Line>)
    }
}

type Tested = HomelabInterlock<Simulated>;

/// What is wrong with a plant.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// Somebody bridged the contact, so it never opens.
    Bridged,
    /// The stop opens its contact but does not cut the machine.
    NotCutting,
    /// The relay has no power.
    Dead,
}

struct Plant {
    pressed: Arc<AtomicBool>,
    dead: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    /// Frames that the machine took, apart from questions.
    taken: Arc<Mutex<Vec<u8>>>,
}

impl Drop for Plant {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
    }
}

fn terminal(name: &str) -> std::io::Result<File> {
    let (mut master, mut slave) = (0, 0);
    let mut path = [0; 128];
    // SAFETY: both numbers and the name have room, and the two last arguments may be null.
    let done = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            path.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if done != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the number belongs to an open end that nothing else owns.
    drop(unsafe { OwnedFd::from_raw_fd(slave) });
    // SAFETY: the call wrote a terminated name.
    let path = unsafe { std::ffi::CStr::from_ptr(path.as_ptr()) };
    let path = PathBuf::from(path.to_string_lossy().into_owned());
    PLACES.with_borrow_mut(|places| places.insert(name.into(), path));
    // SAFETY: the number belongs to the open end of the terminal, and nothing else owns it.
    Ok(unsafe { File::from_raw_fd(master) })
}

/// Plays a device: `reply` gets everything that has come and gives an answer once it is whole.
fn device(
    mut end: File,
    over: Arc<AtomicBool>,
    mut reply: impl FnMut(&mut Vec<u8>) -> Option<Vec<u8>> + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut heard = Vec::new();
        let mut part = [0; 64];
        while !over.load(Ordering::SeqCst) {
            // WHY: while the pack has the port closed, reading fails at once.
            let Ok(count) = end.read(&mut part) else {
                sleep(Duration::from_millis(5));
                continue;
            };
            heard.extend_from_slice(&part[..count]);
            if let Some(answer) = reply(&mut heard) {
                drop(end.write_all(&answer));
            }
        }
    });
}

fn plant(fault: Fault) -> std::io::Result<Plant> {
    let plant = Plant {
        pressed: Arc::default(),
        dead: Arc::new(AtomicBool::new(fault == Fault::Dead)),
        over: Arc::default(),
        taken: Arc::default(),
    };
    let (pressed, taken) = (plant.pressed.clone(), plant.taken.clone());
    device(terminal(PORT)?, plant.over.clone(), move |heard| {
        let cut = pressed.load(Ordering::SeqCst) && fault != Fault::NotCutting;
        let came = std::mem::take(heard);
        if cut {
            return None;
        }
        let orders = came.iter().filter(|byte| byte.is_ascii_digit());
        taken.lock().ok()?.extend(orders);
        came.contains(&b'?').then(|| b"RUN\n".to_vec())
    });
    let (pressed, dead) = (plant.pressed.clone(), plant.dead.clone());
    device(terminal(DEVICE)?, plant.over.clone(), move |heard| {
        if heard.len() < 8 {
            return None;
        }
        heard.clear();
        let open = pressed.load(Ordering::SeqCst) && fault != Fault::Bridged;
        (!dead.load(Ordering::SeqCst)).then(|| answer(3, !open))
    });
    Ok(plant)
}

/// The person at the stop.
fn press(plant: &Plant, times: u32) -> std::thread::JoinHandle<()> {
    let pressed = plant.pressed.clone();
    std::thread::spawn(move || {
        for _ in 0..times {
            sleep(Duration::from_millis(500));
            pressed.store(true, Ordering::SeqCst);
            sleep(Duration::from_millis(1_600));
            pressed.store(false, Ordering::SeqCst);
        }
    })
}

fn setup() -> Value {
    json!({
        "name": "환풍기", "port": PORT, "device": DEVICE,
        "relay": {"unit": 3, "input": 0},
        "status": {"hex": "3f 0a", "running": "52 55 4e"},
        "stop": "30 0a",
        "commands": [{"name": "켜기", "hex": "31 0a", "watch_seconds": 2}],
    })
}

fn both() -> Value {
    json!({"name": "환풍기", "port": PORT, "device": DEVICE})
}

fn refused(result: PackResult<Outcome>) -> ErrorCode {
    match result {
        Err(error) => error.code,
        Ok(outcome) => panic!("it was not refused: {}", outcome.output),
    }
}

/// Runs the test with the number of presses that the seed of the test host asks for.
fn test(host: &MemoryHost, plant: &Plant, seconds: u64) -> PackResult<Value> {
    let person = press(plant, 3);
    let mut input = both();
    input["seconds"] = seconds.into();
    let tested = host.run::<Tested>("test", input);
    drop(person.join());
    tested.map(|outcome| outcome.output)
}

fn later(host: &MemoryHost, action: &str, input: Value, by_ms: u64) -> PackResult<Outcome> {
    let mut request = host.request(action, input);
    request.now_ms += by_ms;
    Tested::default().invoke(host, &request)
}

fn taken(plant: &Plant) -> String {
    let taken = plant.taken.lock().map(|taken| taken.clone());
    String::from_utf8(taken.unwrap_or_default()).unwrap_or_default()
}

#[test]
fn a_tested_stop_allows_a_command_that_was_confirmed_twice(
) -> Result<(), Box<dyn std::error::Error>> {
    let plant = plant(Fault::None)?;
    let host = MemoryHost::for_pack::<Tested>()?;
    host.run::<Tested>("setup", setup())?;
    let wanted = json!({"name": "환풍기", "command": "켜기"});
    assert_eq!(
        refused(host.run::<Tested>("prepare", wanted.clone())),
        ErrorCode::Denied
    );

    let tested = test(&host, &plant, 60)?;
    assert_eq!(
        (&tested["proven"], &tested["presses"]),
        (&json!(true), &json!(3))
    );
    assert_eq!(taken(&plant), "");

    let soon = 30_000;
    let code = |host: &MemoryHost| -> PackResult<Value> {
        let prepared = later(host, "prepare", wanted.clone(), soon)?;
        let mut input = both();
        input["code"] = prepared.output["code"].clone();
        Ok(input)
    };
    let mut wrong = code(&host)?;
    let right = wrong.clone();
    wrong["code"] = "999999".into();
    assert_eq!(
        refused(later(&host, "confirm", wrong, soon)),
        ErrorCode::Denied
    );
    assert_eq!(
        refused(later(&host, "confirm", right, soon)),
        ErrorCode::NotFound
    );
    let slow = code(&host)?;
    assert_eq!(
        refused(later(&host, "confirm", slow, soon + 121_000)),
        ErrorCode::TimedOut
    );
    assert_eq!(taken(&plant), "");

    let input = code(&host)?;
    let done = later(&host, "confirm", input.clone(), soon)?.output;
    assert_eq!(
        (&done["sent"]["state"], &done["stopped"]),
        (&json!("sent"), &json!(null))
    );
    assert_eq!(taken(&plant), "1");
    assert_eq!(
        refused(later(&host, "confirm", input, soon)),
        ErrorCode::NotFound
    );

    plant.pressed.store(true, Ordering::SeqCst);
    let input = code(&host)?;
    assert!(later(&host, "confirm", input, soon).is_err());
    plant.pressed.store(false, Ordering::SeqCst);

    let input = code(&host)?;
    let dead = plant.dead.clone();
    let fails = std::thread::spawn(move || {
        sleep(Duration::from_millis(900));
        dead.store(true, Ordering::SeqCst);
    });
    let done = later(&host, "confirm", input, soon)?.output;
    drop(fails.join());
    assert_eq!(done["stopped"], "no_relay");
    assert_eq!(taken(&plant), "110");
    plant.dead.store(false, Ordering::SeqCst);

    let day = later(&host, "prepare", wanted, soon + PROOF_MS);
    assert_eq!(refused(day), ErrorCode::Denied);
    later(&host, "stop", json!({"name": "환풍기", "port": PORT}), soon)?;
    assert_eq!(taken(&plant), "1100");
    host.run::<Tested>("setup", setup())?;
    let changed = host.run::<Tested>("status", json!({}))?;
    assert_eq!(changed.output["machines"][0]["until_ms"], json!(null));
    Ok(())
}

#[test]
fn without_a_real_stop_commands_stay_off() -> Result<(), Box<dyn std::error::Error>> {
    let results = std::thread::scope(|scope| {
        let runs = [Fault::Bridged, Fault::NotCutting, Fault::Dead].map(|fault| {
            scope.spawn(move || -> Result<String, String> {
                let plant = plant(fault).map_err(|error| error.to_string())?;
                let text = |error: PackError| error.message;
                let host = MemoryHost::for_pack::<Tested>().map_err(text)?;
                host.run::<Tested>("setup", setup()).map_err(text)?;
                let tested = test(&host, &plant, 10).map_err(text)?;
                let wanted = json!({"name": "환풍기", "command": "켜기"});
                assert_eq!(
                    refused(host.run::<Tested>("prepare", wanted)),
                    ErrorCode::Denied
                );
                let mut guess = both();
                guess["code"] = "000007".into();
                assert_eq!(
                    refused(host.run::<Tested>("confirm", guess)),
                    ErrorCode::Denied
                );
                assert_eq!(
                    (&tested["proven"], taken(&plant)),
                    (&json!(false), String::new())
                );
                Ok(tested["problem"].as_str().unwrap_or_default().to_string())
            })
        });
        runs.map(|run| run.join().unwrap_or_else(|_| Err("panicked".into())))
    });
    let expected = ["time_is_over", "time_is_over", "no_relay"].map(|word| Ok(word.to_string()));
    assert_eq!(results, expected);
    Ok(())
}

#[test]
fn a_refused_approval_opens_nothing() -> Result<(), Box<dyn std::error::Error>> {
    let host = MemoryHost::for_pack::<Tested>()?.refusing();
    host.run::<Tested>("setup", setup())?;
    assert_eq!(
        refused(host.run::<Tested>("test", both())),
        ErrorCode::Denied
    );
    let stop = json!({"name": "환풍기", "port": PORT});
    assert_eq!(refused(host.run::<Tested>("stop", stop)), ErrorCode::Denied);
    let mut other = both();
    other["device"] = "/dev/ttyUSB73".into();
    assert_eq!(
        refused(host.run::<Tested>("test", other)),
        ErrorCode::InvalidInput
    );
    Ok(())
}
