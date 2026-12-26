//! Acts in a window that somebody shares through the portal of a GNOME session
//! of its own. A script plays the person: it answers the dialog of GNOME and
//! holds the key that allows clicks.
#![cfg(target_os = "linux")]

mod support;

use std::ops::Deref;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_control_core::held::{Gesture, GuardPlatform, HeldInput, HeldInputLedger};
use lattice_control_core::permissions::TccState;
use lattice_control_core::port::{DesktopPort, Holds, PointerCue};
use lattice_control_core::AtomicKillSwitch;
use lattice_desktop_linux::atspi::AtspiInspector;
use lattice_desktop_linux::caps::Pointing;
use lattice_desktop_linux::probe::LinuxDesktopProbe;
use lattice_desktop_linux::wayland::desk::Desk;
use lattice_desktop_linux::wayland::guard::Hands;
use lattice_desktop_linux::wayland::port::{self, SharedPicture, WaylandDesktop};
use lattice_desktop_linux::wayland::tokens::InFile;
use lattice_desktop_linux::{geometry, process, roles, stop};
use lattice_harness_api::computer::{
    InputEvent, InspectRequest, KillSwitch, LogicalPoint, MouseButton, UiElement, UiInspector,
    UiSnapshot,
};
use lattice_harness_api::HarnessResult;
use lattice_sys::clock;
use support::{soon, Target, SOON};

const TITLE: &str = "Lattice target";
const HOLDS: &str = "LATTICE_HOLDS";
/// The checks of a drag before some of its way is behind it.
const STEPS: usize = 8;
const COVER: &str = "import gi, sys
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
window = Gtk.Window(title='Cover')
window.connect('map-event', lambda *_: print('ready', flush=True))
window.show_all()
Gtk.main()
";

fn token_file(name: &str) -> PathBuf {
    let place = std::env::var_os("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    PathBuf::from(place).join(format!("lattice-{name}"))
}

fn person() -> Target {
    Target::run(
        include_str!("person.py"),
        &[concat!(env!("CARGO_MANIFEST_DIR"), "/tests/person.py")],
    )
}

fn does(person: &mut Target, act: &str) {
    person.tell(act);
    let answer = person
        .lines
        .recv_timeout(SOON * 4)
        .expect("the person answers");
    assert_eq!(answer, "done", "{act}");
}

fn ask(name: &str) -> HarnessResult<Arc<Desk>> {
    let caps = LinuxDesktopProbe::from_env()
        .run()
        .wayland
        .expect("wayland");
    Desk::open(caps, Arc::new(InFile::new(token_file(name))))
}

/// Asks for a window while the person answers with `act`.
fn answered(person: &mut Target, name: &str, act: &str) -> HarnessResult<Arc<Desk>> {
    thread::scope(|scope| {
        let asked = scope
            .spawn(|| ask(name).inspect_err(|error| println!("{name} was not shared: {error}")));
        does(person, act);
        asked.join().expect("thread")
    })
}

/// A shared window as the program sees it.
struct Shared {
    desk: Arc<Desk>,
    desktop: WaylandDesktop,
    inspector: AtspiInspector,
    runtime: tokio::runtime::Runtime,
    density: OnceLock<f64>,
}

/// The same with the person and the program around it.
struct Session {
    person: Target,
    target: Target,
    shared: Shared,
}

impl Deref for Session {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        &self.shared
    }
}

impl Session {
    fn open(name: &str) -> Self {
        let mut person = person();
        let target = Target::open();
        does(&mut person, &format!("place 100 60 520 480 {TITLE}"));
        let desk = answered(&mut person, name, &format!("share {TITLE}")).expect("a window");
        does(&mut person, &format!("raise {TITLE}"));
        let shared = Shared::new(desk);
        soon("the target in front", || {
            let front = shared.desktop.front().ok()?;
            (front.process.pid == target.child.id()).then_some(())
        });
        Self {
            person,
            target,
            shared,
        }
    }
}

impl Shared {
    fn new(desk: Arc<Desk>) -> Self {
        let inspector = port::inspector(&desk).expect("inspector");
        Self {
            desktop: WaylandDesktop::new(desk.clone(), inspector.cache()).expect("desktop"),
            desk,
            inspector,
            runtime: tokio::runtime::Runtime::new().expect("runtime"),
            density: OnceLock::new(),
        }
    }

    fn read(&self) -> UiSnapshot {
        soon("a snapshot", || {
            let request = InspectRequest {
                app_bundle_id: None,
                max_elements: 600,
                max_depth: 24,
                roles: Vec::new(),
            };
            self.runtime.block_on(self.inspector.inspect(request)).ok()
        })
    }

    fn element(&self, label: &str) -> UiElement {
        soon(label, || {
            let elements = self.read().elements;
            elements.into_iter().find(|element| element.label == label)
        })
    }

    fn act_while(&self, event: &InputEvent, allowed: &dyn Fn() -> bool) -> HarnessResult<()> {
        let ledger = HeldInputLedger::default();
        let holds = Holds::new(&ledger, 1, &|| 1);
        let display = SharedPicture::new(self.desk.clone()).displays()?[0];
        let result = self.desktop.actuate(event, &display, &holds, allowed);
        assert!(ledger.held().is_empty());
        result
    }

    fn act(&self, event: &InputEvent) -> HarnessResult<()> {
        self.act_while(event, &|| true)
    }

    /// Clicks after a pause, so that two clicks never count as a double one.
    fn click(&self, at: LogicalPoint) -> HarnessResult<()> {
        thread::sleep(Duration::from_millis(450));
        self.act(&InputEvent::Click {
            at,
            button: MouseButton::Left,
            count: 1,
        })
    }

    /// How many pixels of the picture stand for one unit of the target.
    fn density(&self) -> f64 {
        *self
            .density
            .get_or_init(|| (self.element("Pad").frame.width / 520.0).round())
    }

    /// A place in the pad, in units of the target.
    fn pad(&self, dx: f64, dy: f64) -> LogicalPoint {
        let pad = self.element("Pad").frame;
        LogicalPoint {
            x: pad.x + dx * self.density(),
            y: pad.y + dy * self.density(),
        }
    }

    fn focus(&self, label: &str) {
        self.click(self.element(label).frame.center())
            .expect("click");
        soon("the focus", || {
            let focused = self
                .runtime
                .block_on(self.inspector.focused_element())
                .expect("focus")?;
            (focused.label == label).then_some(())
        });
    }

    fn grab(&self, native: PixelRect, app: Option<String>) -> HarnessResult<Frame> {
        let picture = SharedPicture::new(self.desk.clone());
        picture.grab(&GrabPlan {
            region: geometry::logical(native),
            width: native.width,
            height: native.height,
            native,
            app_bundle_id: app,
            display: picture.displays()?[0],
        })
    }
}

#[test]
#[ignore = "needs a GNOME session and its Eval"]
fn a_shared_window_is_read_seen_and_acted_in() {
    let mut session = Session::open("all");
    assert_eq!(session.desk.caps().pointing, Pointing::WhileKeyIsHeld);
    let granted = session.desktop.permissions();
    assert_eq!(granted.screen_recording, TccState::Granted);
    assert_eq!(granted.accessibility, TccState::Granted);

    let snapshot = session.read();
    assert_eq!(snapshot.window_title, TITLE);
    assert!(session.element("Secret").secure);

    let pad = session.element("Pad").frame;
    let native = PixelRect {
        x: pad.x as i64,
        y: pad.y as i64,
        width: pad.width as u32,
        height: pad.height as u32,
    };
    let app = process::app_id(session.target.child.id());
    assert_eq!(snapshot.app_bundle_id, app);
    let frame = session.grab(native, Some(app)).expect("frame");
    let blue = |pixel: &[u8]| pixel == [0, 0, 255, 255];
    assert!(frame.rgba.chunks(4).all(blue), "the pad and its place");
    assert!(session.grab(native, Some("another".into())).is_err());

    let save = session.element("Save");
    let press = InputEvent::AxAction {
        element_id: save.id.clone(),
        action: roles::PRESS.into(),
    };
    session.act(&press).expect("press");
    session.target.wait("clicked");

    let refused = session.click(save.frame.center()).expect_err("no key");
    assert!(refused.to_string().contains("holds down"), "{refused}");
    does(&mut session.person, "hold");
    soon("the key", || session.click(save.frame.center()).ok());
    session.target.wait("clicked");

    let density = session.density();
    let corners = [
        (1.0, 1.0),
        (133.0, 21.0),
        (pad.width / density - 3.0, pad.height / density - 3.0),
    ];
    let mut origin = None;
    for (dx, dy) in corners {
        let at = session.pad(dx, dy);
        let hit = session.desktop.windows_at(&[at]).expect("window");
        assert_eq!(hit[0].process.pid, session.target.child.id());
        session.click(at).expect("click");
        let down = session.target.wait("press");
        session.target.wait("release");
        let came = |place: i64, asked: f64| place - (asked / density) as i64;
        let here = (came(down[1], at.x), came(down[2], at.y));
        let first = *origin.get_or_insert(here);
        println!("asked {at:?}, came {down:?}");
        assert!((here.0 - first.0).abs() <= 1 && (here.1 - first.1).abs() <= 1);
    }

    let (from, to) = (session.pad(20.0, 20.0), session.pad(220.0, 60.0));
    session.act(&InputEvent::Drag { from, to }).expect("drag");
    let down = session.target.wait("press");
    let up = session.target.wait("release");
    assert!((up[1] - down[1] - 200).abs() <= 1 && (up[2] - down[2] - 40).abs() <= 1);
    let at = session.pad(50.0, 50.0);
    // WHY: GTK 3 swaps left and right of every wheel on Wayland, that of a mouse too.
    for (dx, dy, direction) in [(0, 3, 0), (0, -3, 1), (3, 0, 3), (-3, 0, 2)] {
        session
            .act(&InputEvent::Scroll { at, dx, dy })
            .expect("scroll");
        assert_eq!(session.target.wait("scroll"), [direction]);
    }
    let chord = InputEvent::Key {
        chord: vec!["ctrl".into(), "z".into()],
    };
    session.act(&chord).expect("chord");
    session.target.wait("key");
    let key = session.target.wait("key");
    assert_eq!((key[0], key[1] & 0xff), (i64::from(b'z'), 4));

    for (label, text) in [
        ("Name", "Hello, 안녕하세요! é [x]"),
        ("Letter", "첫 줄\nsecond\tline"),
    ] {
        session.focus(label);
        session
            .act(&InputEvent::Type { text: text.into() })
            .expect("type");
        assert_eq!(session.element(label).value.as_deref(), Some(text));
    }
    session.focus("Pad");
    let typed = session.act(&InputEvent::Type { text: "aB".into() });
    println!("typing where nothing can be read back: {typed:?}");
    let keys: Vec<i64> = (0..3).map(|_| session.target.wait("key")[0]).collect();
    assert_eq!(keys, [i64::from(b'a'), 0xffe1, i64::from(b'B')]);

    does(&mut session.person, "let-go");
    soon("the key is up", || session.click(at).err());
}

#[test]
#[ignore = "needs a GNOME session and its Eval"]
fn the_person_and_other_windows_stop_the_pointer() {
    let mut session = Session::open("stops");
    does(&mut session.person, "hold");
    soon("the key", || session.click(session.pad(30.0, 30.0)).ok());

    let (send, seen) = channel();
    let send = Mutex::new(send);
    let _watch = session
        .desktop
        .watch_input(Arc::new(move |marker| {
            let _ = send.lock().expect("lock").send(marker);
        }))
        .expect("watch");
    session.click(session.pad(60.0, 30.0)).expect("click");
    thread::sleep(Duration::from_millis(300));
    assert!(seen.try_recv().is_err(), "an own move is not the person's");
    does(&mut session.person, "move 300 300");
    assert_eq!(seen.recv_timeout(SOON), Ok(0));
    does(&mut session.person, "let-go");
    thread::sleep(Duration::from_millis(300));
    assert!(seen.try_iter().count() >= 1, "the key tells too");
    does(&mut session.person, "hold");

    let cover = Target::run(COVER, &[]);
    does(&mut session.person, "above Cover");
    does(&mut session.person, "place 400 50 540 600 Cover");
    does(&mut session.person, "raise Cover");
    soon("another focus", || session.desktop.front().err());
    assert!(session.act(&InputEvent::Type { text: "x".into() }).is_err());
    does(&mut session.person, &format!("raise {TITLE}"));
    soon("the focus", || session.desktop.front().ok());
    while session.target.lines.try_recv().is_ok() {}
    let (free, under) = (session.pad(30.0, 30.0), session.pad(400.0, 30.0));
    for round in 0..24 {
        let to = |to| session.act(&InputEvent::Move { to });
        to(free).expect("a free place");
        assert!(to(under).is_err(), "covered, but not in round {round}");
    }
    assert!(session.click(under).is_err());
    does(&mut session.person, "place 90 50 540 600 Cover");
    let covered = session.click(free).expect_err("covered");
    thread::sleep(Duration::from_millis(300));
    assert!(session.target.lines.try_recv().is_err(), "nothing arrived");
    println!("{covered}");
    assert!(covered.to_string().contains("covers"), "{covered}");
    drop(cover);
    soon("the way is free", || {
        session.click(session.pad(30.0, 30.0)).ok()
    });

    does(
        &mut session.person,
        &format!("place 100 60 700 560 {TITLE}"),
    );
    soon("the new size", || {
        (session.element("Pad").frame.width > 600.0 * session.density()).then_some(())
    });
    while session.target.lines.try_recv().is_ok() {}
    let (near, far) = (session.pad(2.0, 2.0), session.pad(650.0, 40.0));
    session.click(near).expect("click");
    let first = session.target.wait("press");
    session.click(far).expect("click");
    let second = session.target.wait("press");
    assert!((second[1] - first[1] - 648).abs() <= 1);

    session.desktop.cue(PointerCue::Show(near));
    does(&mut session.person, "close Lattice AI");
    let ended = soon("the end", || session.desktop.front().err());
    println!("{ended}");
    assert!(session.click(near).is_err());
    let granted = session.desktop.permissions();
    assert_eq!(granted.screen_recording, TccState::NotGranted);
}

#[test]
#[ignore = "needs a GNOME session and its Eval"]
fn the_stop_shortcut_ends_a_drag_and_lets_go() {
    let mut session = Session::open("stop");
    assert!(session.desk.has_stop_shortcut());
    let switch = AtomicKillSwitch::new();
    let chord = AtomicKillSwitch::default_chord().expect("chord");
    let _tied = stop::register_hotkey(switch.clone(), chord).expect("a shortcut");
    does(&mut session.person, "hold");
    let (from, to) = (session.pad(20.0, 20.0), session.pad(220.0, 60.0));
    soon("the key", || session.click(from).ok());
    session.target.wait("release");
    let drag = InputEvent::Drag { from, to };
    let (Session { person, shared, .. }, waits) = (&mut session, AtomicUsize::new(0));
    let (ended, pressed) = thread::scope(|scope| {
        let (go, started) = channel();
        let presses = scope.spawn(move || {
            started.recv().expect("the drag");
            let at = Instant::now();
            does(person, "stop");
            at
        });
        let ended = shared.act_while(&drag, &|| {
            if waits.fetch_add(1, Ordering::SeqCst) == STEPS {
                go.send(()).expect("the person");
                soon("the stop", || switch.engaged().then_some(()));
            }
            !switch.engaged()
        });
        let pressed = presses.join().expect("thread");
        (ended, pressed)
    });
    assert!(ended.is_err() && switch.is_stopped());
    session.target.wait("press");
    session.target.wait("release");
    println!("let go {:?} after the shortcut", pressed.elapsed());
    assert!(session.click(from).is_err(), "the key has to be held anew");
}

#[test]
#[ignore = "needs a GNOME session and its Eval"]
fn a_refusal_and_a_window_without_input_are_kept() {
    let mut person = person();
    let _target = Target::open();
    let refused = answered(&mut person, "refused", "refuse").err();
    println!("{refused:?}");
    assert!(refused.is_some());
    let desk = answered(&mut person, "watch", &format!("watch {TITLE}")).expect("a window");
    assert_eq!(desk.caps().pointing, Pointing::Never);
    assert!(!desk.caps().control_actions && !desk.caps().holding);
    drop(desk);
    let again = thread::spawn(|| ask("watch"));
    let desk = again.join().expect("thread").expect("no new question");
    assert!(!desk.caps().control_actions);
}

#[test]
#[ignore = "run by the next test in a process of its own"]
fn hold_a_button_for_ever() {
    if std::env::var_os(HOLDS).is_none() {
        return;
    }
    let shared = Shared::new(ask("held").expect("a window"));
    soon("the target in front", || shared.desktop.front().ok());
    let (from, to) = (shared.pad(20.0, 20.0), shared.pad(220.0, 60.0));
    let asked = AtomicUsize::new(0);
    let drag = InputEvent::Drag { from, to };
    soon("the key", || {
        let result = shared.act_while(&drag, &|| {
            if asked.fetch_add(1, Ordering::SeqCst) > STEPS {
                thread::sleep(Duration::from_secs(60));
            }
            true
        });
        asked.store(0, Ordering::SeqCst);
        result.ok()
    });
}

#[test]
#[ignore = "needs a GNOME session and its Eval"]
fn what_a_dead_worker_held_is_let_go() {
    let mut person = person();
    let target = Target::open();
    let this = std::env::current_exe().expect("this program");
    let mut worker = Command::new(this)
        .args(["--exact", "hold_a_button_for_ever", "--ignored"])
        .env(HOLDS, "1")
        .spawn()
        .expect("a worker");
    let started = clock::process_started(worker.id()).expect("its start");
    does(&mut person, &format!("share {TITLE}"));
    does(&mut person, &format!("raise {TITLE}"));
    thread::sleep(Duration::from_secs(1));
    does(&mut person, "hold");
    target.wait("press");
    target.wait("motion");
    thread::sleep(Duration::from_millis(500));
    while let Ok(line) = target.lines.try_recv() {
        assert!(!line.starts_with("release"), "the button is still down");
    }
    let caps = LinuxDesktopProbe::from_env()
        .run()
        .wayland
        .expect("wayland");
    let mut hands = Hands::new(&caps);
    let from = Instant::now();
    let reaper = {
        let pid = worker.id();
        let reaper = thread::spawn(move || worker.wait());
        assert!(hands.end_worker(pid, started));
        reaper
    };
    assert!(hands.release(&HeldInput {
        slot: 0,
        gesture: Gesture::Drag,
        code: 0x110,
        posted: true,
        x: 0.0,
        y: 0.0,
    }));
    target.wait("release");
    println!("let go {:?} after the order", from.elapsed());
    reaper.join().expect("thread").expect("the end");
}
