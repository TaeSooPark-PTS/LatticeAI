#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::consent::{ConsentRequest, FieldValue};
use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_control_core::held::{Gesture, GuardPlatform, HeldInput, HeldInputLedger};
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::port::{DesktopPort, Holds, PanelAnswer, PointerCue, Question};
use lattice_control_core::BootMs;
use lattice_desktop_linux::geometry::{self, Pixel};
use lattice_desktop_linux::x11::capture::ScreenCapture;
use lattice_desktop_linux::x11::guard::Hands;
use lattice_desktop_linux::x11::port::{self, X11Desktop};
use lattice_desktop_linux::x11::watch;
use lattice_desktop_linux::{process, roles};
use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, InspectRequest, LogicalPoint, MouseButton, UiElement, UiInspector,
    UiSnapshot,
};
use lattice_harness_api::HarnessResult;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt};
use x11rb::protocol::xtest;
use x11rb::rust_connection::RustConnection;

const SOON: Duration = Duration::from_secs(5);
const BLUE: [u8; 4] = [0, 0, 255, 255];

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tries until it works.
fn soon<T>(what: &str, mut attempt: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + SOON;
    loop {
        if let Some(found) = attempt() {
            return found;
        }
        assert!(Instant::now() < deadline, "never happened: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

struct Target {
    child: Child,
    lines: Receiver<String>,
}

impl Target {
    fn open() -> Self {
        Self::run(include_str!("target.py"))
    }

    fn run(program: &str) -> Self {
        let python = std::env::var("LATTICE_PYTHON").unwrap_or_else(|_| "python3".into());
        let mut child = Command::new(python)
            .args(["-c", program])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("target");
        let output = child.stdout.take().expect("output");
        let (send, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        let target = Self { child, lines };
        target.wait("ready");
        target
    }

    /// The numbers of the next line that starts with `name`.
    fn wait(&self, name: &str) -> Vec<i64> {
        let deadline = Instant::now() + SOON;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {name}"));
            let mut parts = line.split(' ');
            if parts.next() == Some(name) {
                return parts.filter_map(|part| part.parse().ok()).collect();
            }
        }
    }
}

/// Asks and has a button of the message pressed after `before`.
fn answered(desktop: &X11Desktop, button: &str, before: impl FnOnce()) -> PanelAnswer {
    let mut messages = Target::run(include_str!("messages.py"));
    let question = Question::Action(Box::new(ConsentRequest {
        action_digest: [0; 32],
        app: "gedit".into(),
        origin: None,
        document_id: "Draft".into(),
        fields: vec![FieldValue {
            name: "type".into(),
            value: "<b>안녕하세요</b>".into(),
        }],
        evidence: vec!["You asked for a greeting.".into()],
        asked_at: BootMs::new([0; 16], 0),
    }));
    thread::scope(|scope| {
        let asked = scope.spawn(|| desktop.ask(&question));
        messages.wait("asked");
        thread::sleep(Duration::from_millis(700));
        before();
        thread::sleep(Duration::from_millis(100));
        let input = messages.child.stdin.as_mut().expect("input");
        writeln!(input, "{button}").expect("press");
        let answer = asked.join().expect("thread").expect("answer");
        messages.wait("closed");
        answer
    })
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Session {
    target: Target,
    desktop: X11Desktop,
    inspector: lattice_desktop_linux::atspi::AtspiInspector,
    runtime: tokio::runtime::Runtime,
    _alone: MutexGuard<'static, ()>,
}

impl Session {
    fn open() -> Self {
        let alone = alone();
        let target = Target::open();
        let inspector = port::inspector().expect("inspector");
        let desktop = X11Desktop::new(inspector.cache()).expect("desktop");
        soon("the target in front", || {
            let front = desktop.front().ok()?;
            (front.process.pid == target.child.id()).then_some(())
        });
        Self {
            target,
            desktop,
            inspector,
            runtime: tokio::runtime::Runtime::new().expect("runtime"),
            _alone: alone,
        }
    }

    fn read(&self) -> UiSnapshot {
        soon("a snapshot", || {
            let request = InspectRequest {
                app_bundle_id: Some(self.app()),
                max_elements: 600,
                max_depth: 24,
                roles: Vec::new(),
            };
            self.runtime.block_on(self.inspector.inspect(request)).ok()
        })
    }

    fn app(&self) -> String {
        process::app_id(self.target.child.id())
    }

    fn element(&self, label: &str) -> UiElement {
        soon(label, || {
            let elements = self.read().elements;
            elements.into_iter().find(|element| element.label == label)
        })
    }

    fn act(&self, event: &InputEvent) -> HarnessResult<()> {
        let ledger = HeldInputLedger::default();
        let holds = Holds::new(&ledger, 1, &|| 1);
        let display = self.read().display;
        let result = self.desktop.actuate(event, &display, &holds, &|| true);
        assert!(ledger.held().is_empty());
        result
    }

    /// Clicks after a pause, so that two clicks never count as a double one.
    fn click(&self, at: LogicalPoint) {
        thread::sleep(Duration::from_millis(450));
        self.act(&InputEvent::Click {
            at,
            button: MouseButton::Left,
            count: 1,
        })
        .expect("click");
    }

    fn type_into(&self, label: &str, text: &str) -> String {
        self.click(self.element(label).frame.center());
        soon("the focus", || {
            let focused = self
                .runtime
                .block_on(self.inspector.focused_element())
                .expect("focus")?;
            (focused.label == label).then_some(())
        });
        self.act(&InputEvent::Type { text: text.into() })
            .expect("type");
        self.element(label).value.unwrap_or_default()
    }
}

/// Input that comes from another program.
struct Stranger {
    x: RustConnection,
    root: u32,
}

impl Stranger {
    fn connect() -> Self {
        Self::on(None)
    }

    fn on(display: Option<&str>) -> Self {
        let (x, screen) = RustConnection::connect(display).expect("server");
        let root = x.setup().roots[screen].root;
        Self { x, root }
    }

    fn fake(&self, kind: u8, detail: u8) {
        xtest::fake_input(&self.x, kind, detail, 0, self.root, 0, 0, 0)
            .expect("send")
            .check()
            .expect("input");
    }

    fn move_to(&self, x: i16, y: i16) {
        let kind = xproto::MOTION_NOTIFY_EVENT;
        xtest::fake_input(&self.x, kind, 0, 0, self.root, x, y, 0)
            .expect("send")
            .check()
            .expect("input");
    }

    fn map(&self, buttons: &[u8]) {
        self.x
            .set_pointer_mapping(buttons)
            .expect("send")
            .reply()
            .expect("mapping");
    }

    fn mapping(&self) -> Vec<u8> {
        self.x
            .get_pointer_mapping()
            .expect("send")
            .reply()
            .expect("mapping")
            .map
    }
}

#[test]
#[ignore = "drives the live desktop"]
fn controls_are_read_and_pressed() {
    let session = Session::open();
    let snapshot = session.read();
    assert_eq!(snapshot.window_title, "Lattice target");
    assert_eq!(snapshot.app_bundle_id, session.app());
    assert!(!snapshot.truncated);
    assert_eq!(snapshot.elements[0].role, "AXWindow");
    let of = |label| session.element(label);
    assert_eq!(of("Name").role, "AXTextField");
    assert_eq!(of("Note").value.as_deref(), Some("old "));
    let secret = of("Secret");
    assert!(secret.secure && secret.value.is_none());
    assert_eq!(secret.role, roles::SECURE_TEXT_FIELD);
    assert_eq!(of("Letter").role, "AXTextArea");
    assert_eq!(of("Agree").value.as_deref(), Some("0"));

    let save = of("Save");
    assert_eq!(save.role, "AXButton");
    assert_eq!(save.actions, [roles::PRESS]);
    session
        .act(&InputEvent::AxAction {
            element_id: save.id.clone(),
            action: roles::PRESS.into(),
        })
        .expect("press");
    session.target.wait("clicked");
    session.click(save.frame.center());
    session.target.wait("clicked");

    let facts = |label| session.desktop.text_sink(&of(label).id).expect("facts");
    assert!(facts("Name").value_settable && facts("Name").readback_matches);
    assert!(!facts("Secret").readback_matches);
    assert!(!facts("Name").submits_while_typing);
}

#[test]
#[ignore = "drives the live desktop"]
fn clicks_land_on_the_pixel_with_any_order_of_the_buttons() {
    let session = Session::open();
    let pad = session.element("Pad").frame;
    let stranger = Stranger::connect();
    let before = stranger.mapping();
    let mut left_handed = before.clone();
    left_handed.swap(0, 2);
    for map in [&before, &left_handed] {
        stranger.map(map);
        for (dx, dy) in [
            (1.0, 1.0),
            (133.0, 21.0),
            (pad.width - 2.0, pad.height - 2.0),
        ] {
            let at = LogicalPoint {
                x: pad.x + dx,
                y: pad.y + dy,
            };
            let hit = session.desktop.windows_at(&[at]).expect("window");
            assert_eq!(hit[0].process.pid, session.target.child.id());
            assert_eq!(
                hit[0].window,
                session.desktop.front().expect("front").window
            );
            session.click(at);
            let down = session.target.wait("press");
            assert_eq!(down[0], 1);
            assert!((down[1] as f64 - at.x).abs() <= 1.0, "{down:?} {at:?}");
            assert!((down[2] as f64 - at.y).abs() <= 1.0, "{down:?} {at:?}");
            session.target.wait("release");
        }
    }
    stranger.map(&before);
}

#[test]
#[ignore = "drives the live desktop"]
fn drags_the_wheel_and_chords_arrive() {
    let session = Session::open();
    let pad = session.element("Pad").frame;
    let point = |dx: f64, dy: f64| LogicalPoint {
        x: pad.x + dx,
        y: pad.y + dy,
    };
    let (from, to) = (point(20.0, 20.0), point(220.0, 60.0));
    session.act(&InputEvent::Drag { from, to }).expect("drag");
    assert_eq!(session.target.wait("press")[1], from.x as i64);
    session.target.wait("motion");
    let up = session.target.wait("release");
    assert_eq!((up[1], up[2]), (to.x as i64, to.y as i64));

    let at = point(50.0, 50.0);
    for (dx, dy, direction) in [(0, 3, 0), (0, -3, 1), (3, 0, 2), (-3, 0, 3)] {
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
}

#[test]
#[ignore = "drives the live desktop"]
fn text_of_any_script_is_typed_or_filled_in() {
    let session = Session::open();
    let text = "Hello, 안녕하세요! é 😀 [x]";
    assert_eq!(session.type_into("Name", text), text);
    assert_eq!(session.type_into("Note", text), format!("old {text}"));
    let lines = "첫 줄\nsecond\tline";
    assert_eq!(session.type_into("Letter", lines), lines);
    let longer = "가나다라마바사아자차카타파하 거너더러머버서어저처커터퍼허";
    assert_eq!(
        session.type_into("Letter", longer).replace(lines, ""),
        longer
    );
    session.click(session.element("Secret").frame.center());
    let refused = session.act(&InputEvent::Type { text: "x".into() });
    assert!(refused.is_err());
}

#[test]
#[ignore = "drives the live desktop"]
fn only_own_input_carries_the_marker() {
    let session = Session::open();
    let (send, seen) = channel();
    let send = Mutex::new(send);
    let _watch = watch::watch_person(Arc::new(move |marker| {
        let _ = send.lock().expect("lock").send(marker);
    }))
    .expect("watch");
    session.click(session.element("Pad").frame.center());
    assert_eq!(seen.recv_timeout(SOON), Ok(session.desktop.marker()));
    let stranger = Stranger::connect();
    stranger.fake(xproto::BUTTON_PRESS_EVENT, 1);
    stranger.fake(xproto::BUTTON_RELEASE_EVENT, 1);
    assert_eq!(seen.recv_timeout(SOON), Ok(0));
    session.click(session.element("Pad").frame.center());
    assert_eq!(seen.recv_timeout(SOON), Ok(session.desktop.marker()));
    assert!(seen.try_recv().is_err());
}

#[test]
#[ignore = "drives the live desktop"]
fn what_a_dead_worker_held_is_let_go() {
    let session = Session::open();
    session.click(session.element("Pad").frame.center());
    let stranger = Stranger::connect();
    let mut hands = Hands::new().expect("hands");
    for (gesture, kind, code) in [
        (Gesture::Press, xproto::BUTTON_PRESS_EVENT, 1),
        (Gesture::Key, xproto::KEY_PRESS_EVENT, 38),
    ] {
        stranger.fake(kind, code);
        let held = HeldInput {
            slot: 0,
            gesture,
            code: u32::from(code),
            posted: true,
            x: 0.0,
            y: 0.0,
        };
        assert!(hands.is_down(&held));
        assert!(!hands.is_physically_down(&held));
        assert!(hands.release(&held));
        assert!(!hands.is_down(&held));
    }
}

fn grab(
    screen: &ScreenCapture,
    display: DisplayInfo,
    native: PixelRect,
    app: Option<String>,
) -> Frame {
    screen
        .grab(&GrabPlan {
            region: geometry::logical(native),
            width: native.width,
            height: native.height,
            native,
            app_bundle_id: app,
            display,
        })
        .expect("frame")
}

#[test]
#[ignore = "drives the live desktop"]
fn a_window_is_seen_behind_others_and_without_the_ring() {
    let session = Session::open();
    let pad = session.element("Pad").frame;
    let app = session.app();
    let screen = ScreenCapture::new().expect("capture");
    let displays = screen.displays().expect("monitors");
    let region = screen.app_region(&app).expect("region");
    assert!(region.contains(pad.center()));
    let corner =
        geometry::pixel_of(&displays, None, LogicalPoint { x: pad.x, y: pad.y }).expect("pixel");
    let native = PixelRect {
        x: corner.x,
        y: corner.y,
        width: pad.width as u32,
        height: pad.height as u32,
    };
    let all_blue = |frame: &Frame| frame.rgba.chunks(4).all(|pixel| pixel == BLUE);
    soon("the window in the picture", || {
        all_blue(&grab(&screen, displays[0], native, Some(app.clone()))).then_some(())
    });
    assert!(all_blue(&grab(&screen, displays[0], native, None)));

    session.desktop.cue(PointerCue::Show(pad.center()));
    thread::sleep(Duration::from_millis(200));
    assert!(
        session.desktop.windows_at(&[pad.center()]).expect("window")[0]
            .process
            .pid
            == session.target.child.id()
    );
    assert!(all_blue(&grab(
        &screen,
        displays[0],
        native,
        Some(app.clone())
    )));
    session.desktop.cue(PointerCue::Hide);

    let stranger = Stranger::connect();
    let cover = stranger.x.generate_id().expect("id");
    let white = xproto::CreateWindowAux::new()
        .background_pixel(0xff_ffff)
        .override_redirect(1);
    stranger
        .x
        .create_window(
            0,
            cover,
            stranger.root,
            native.x as i16,
            native.y as i16,
            100,
            40,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            0,
            &white,
        )
        .expect("send");
    stranger.x.map_window(cover).expect("send");
    stranger.x.flush().expect("send");
    soon("the cover on the screen", || {
        (!all_blue(&grab(&screen, displays[0], native, None))).then_some(())
    });
    assert!(all_blue(&grab(&screen, displays[0], native, Some(app))));
    let covered = session.act(&InputEvent::Click {
        at: LogicalPoint {
            x: pad.x + 5.0,
            y: pad.y + 5.0,
        },
        button: MouseButton::Left,
        count: 1,
    });
    assert!(covered.is_err());
}

#[test]
#[ignore = "drives the live desktop"]
fn pixels_and_points_are_the_same() {
    let _alone = alone();
    let screen = ScreenCapture::new().expect("capture");
    for display in screen.displays().expect("monitors") {
        let native = PixelRect {
            x: 0,
            y: 0,
            width: display.pixel_width,
            height: display.pixel_height,
        };
        let frame = grab(&screen, display, native, None);
        assert_eq!((frame.width, frame.height), (native.width, native.height));
        let spot = Pixel { x: 7, y: 9 };
        assert_eq!(
            geometry::pixel_of(&[display], None, spot.point()).expect("pixel"),
            spot
        );
    }
}

#[test]
#[ignore = "drives the live desktop"]
fn an_answer_without_a_real_press_is_not_taken_for_a_person() {
    let session = Session::open();
    let allowed = answered(&session.desktop, "allow", || {});
    assert!(allowed.approved);
    assert_eq!(allowed.input, InputOrigin::Own);
    let stranger = Stranger::connect();
    let allowed = answered(&session.desktop, "allow", || {
        stranger.fake(xproto::BUTTON_PRESS_EVENT, 1);
        stranger.fake(xproto::BUTTON_RELEASE_EVENT, 1);
    });
    assert_eq!(allowed.input, InputOrigin::Own);
    assert!(!answered(&session.desktop, "refuse", || {}).approved);
}

#[test]
#[ignore = "drives a desktop that is a window of LATTICE_OUTER_DISPLAY"]
fn a_real_device_is_told_from_a_program() {
    let session = Session::open();
    let outer = std::env::var("LATTICE_OUTER_DISPLAY").expect("LATTICE_OUTER_DISPLAY");
    let hand = Stranger::on(Some(&outer));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let all = seen.clone();
    let _watch = watch::listen(move |event| all.lock().expect("lock").push(event)).expect("watch");
    let mut hands = Hands::new().expect("hands");
    session.click(session.element("Pad").frame.center());
    soon("the own click", || {
        let seen = seen.lock().expect("lock");
        (seen.len() == 2).then(|| {
            assert!(seen
                .iter()
                .all(|event| !event.hardware && event.marker == session.desktop.marker()));
        })
    });
    seen.lock().expect("lock").clear();

    let at = session.element("Pad").frame.center();
    hand.move_to(at.x as i16, at.y as i16);
    hand.fake(xproto::BUTTON_PRESS_EVENT, 1);
    soon("the press of the device", || {
        let seen = seen.lock().expect("lock");
        seen.first()
            .map(|event| assert!(event.hardware && event.marker == 0))
    });
    let held = HeldInput {
        slot: 0,
        gesture: Gesture::Press,
        code: 1,
        posted: true,
        x: 0.0,
        y: 0.0,
    };
    assert!(hands.is_down(&held) && hands.is_physically_down(&held));
    hand.fake(xproto::BUTTON_RELEASE_EVENT, 1);
    soon("the release", || (!hands.is_down(&held)).then_some(()));

    let allowed = answered(&session.desktop, "allow", || {
        hand.fake(xproto::BUTTON_PRESS_EVENT, 1);
        hand.fake(xproto::BUTTON_RELEASE_EVENT, 1);
    });
    assert_eq!(allowed.input, InputOrigin::Foreign);
}

#[test]
#[ignore = "drives the live desktop"]
fn a_large_picture_follows_the_changes() {
    let session = Session::open();
    let screen = ScreenCapture::new().expect("capture");
    let display = screen.displays().expect("monitors")[0];
    let native = PixelRect {
        x: 0,
        y: 0,
        width: display.pixel_width,
        height: display.pixel_height,
    };
    let stranger = Stranger::connect();
    let patch = stranger.x.generate_id().expect("id");
    let brush = stranger.x.generate_id().expect("id");
    let black = xproto::CreateWindowAux::new()
        .background_pixel(0)
        .override_redirect(1);
    let kind = xproto::WindowClass::INPUT_OUTPUT;
    stranger
        .x
        .create_window(0, patch, stranger.root, 10, 10, 200, 60, 0, kind, 0, &black)
        .expect("send");
    stranger.x.map_window(patch).expect("send");
    stranger
        .x
        .create_gc(brush, patch, &xproto::CreateGCAux::new())
        .expect("send");
    stranger.x.flush().expect("send");
    let glimpse = |app: Option<String>| {
        let plan = GrabPlan {
            region: display.logical,
            native,
            width: native.width,
            height: native.height,
            app_bundle_id: app,
            display,
        };
        let from = Instant::now();
        (screen.grab(&plan).expect("frame"), from.elapsed())
    };
    let first = glimpse(None).1;
    let mut later = Vec::new();
    for round in 1..=20u32 {
        let color = round * 0x0a_0505;
        stranger
            .x
            .change_gc(brush, &xproto::ChangeGCAux::new().foreground(color))
            .expect("send");
        let area = xproto::Rectangle {
            x: 0,
            y: 0,
            width: 200,
            height: 60,
        };
        stranger
            .x
            .poly_fill_rectangle(patch, brush, &[area])
            .expect("send")
            .check()
            .expect("paint");
        let (frame, took) = glimpse(None);
        let [_, red, green, blue] = color.to_be_bytes();
        assert_eq!(frame.pixel(100, 40), [red, green, blue, 255]);
        later.push(took);
    }
    later.sort();
    println!(
        "{}x{}: first {first:?}, after a change {:?} to {:?}",
        native.width, native.height, later[10], later[19]
    );
    assert!(session.desktop.front().is_ok());
}
