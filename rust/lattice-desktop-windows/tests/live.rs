#![cfg(windows)]

mod scale;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::consent::{ConsentRequest, FieldValue};
use lattice_control_core::coords::PixelRect;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_control_core::held::{Gesture, GuardPlatform, HeldInput, HeldInputLedger};
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::port::{DesktopPort, Holds, Question};
use lattice_control_core::BootMs;
use lattice_desktop_windows::capture::ScreenCapture;
use lattice_desktop_windows::clipboard::Copies;
use lattice_desktop_windows::geometry::{self, Pixel};
use lattice_desktop_windows::guard::Hands;
use lattice_desktop_windows::port::WindowsDesktop;
use lattice_desktop_windows::trust::{Barrier, HIGH};
use lattice_desktop_windows::uia::UiaInspector;
use lattice_desktop_windows::{display, process, watch};
use lattice_harness_api::computer::{InputEvent, LogicalPoint, MouseButton};
use lattice_harness_api::HarnessResult;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, SetFocus, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// How a program copies: a text, and marks with their content.
fn copy(text: &str, marks: &[(PCWSTR, u32)]) {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    // SAFETY: The clipboard is opened first and closed last, and takes over the memory it is given.
    unsafe {
        for _ in 0..20 {
            if OpenClipboard(None).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        EmptyClipboard().expect("the clipboard is open");
        let put = |format: u32, content: &[u8]| {
            let memory = GlobalAlloc(GMEM_MOVEABLE, content.len()).expect("memory");
            let place = GlobalLock(memory).cast::<u8>();
            place.copy_from_nonoverlapping(content.as_ptr(), content.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(format, Some(HANDLE(memory.0))).expect("copy");
        };
        put(u32::from(CF_UNICODETEXT.0), &bytes);
        for (name, value) in marks {
            put(RegisterClipboardFormatW(*name), &value.to_le_bytes());
        }
        CloseClipboard().expect("close");
    }
}

#[test]
#[ignore = "copies on the live desktop"]
fn copies_are_noticed_and_marked_ones_are_never_read() {
    let _alone = alone();
    let copies = Copies;
    assert!(copies.is_ready());
    let before = copies.change().expect("a number");
    copy("번역 계약 초안은 금요일까지", &[]);
    assert!(copies.change().expect("a number") > before);
    let text = copies.text();
    assert_eq!(text.as_deref(), Some("번역 계약 초안은 금요일까지"));
    for (name, value) in [
        (w!("ExcludeClipboardContentFromMonitorProcessing"), 1),
        (w!("Clipboard Viewer Ignore"), 1),
        (w!("CanIncludeInClipboardHistory"), 0),
        (w!("CanUploadToCloudClipboard"), 0),
    ] {
        copy("correct horse battery staple", &[(name, value)]);
        assert_eq!(copies.text(), None);
    }
    copy("그냥 글", &[(w!("CanIncludeInClipboardHistory"), 1)]);
    assert_eq!(copies.text().as_deref(), Some("그냥 글"));
    let target = Target::open();
    let own = process::app_id(target.child.id());
    assert_eq!(copies.front(), Some(own));
}

const PLACE: (i32, i32, i32, i32) = (200, 150, 400, 300);

const ALT: u16 = 0x12;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

fn say(line: &str) {
    println!("\n{line}");
    std::io::stdout().flush().expect("write");
}

unsafe extern "system" fn target(window: HWND, kind: u32, word: WPARAM, long: LPARAM) -> LRESULT {
    let name = match kind {
        WM_LBUTTONDOWN => "left-down",
        WM_LBUTTONUP => "left-up",
        WM_LBUTTONDBLCLK => "left-double",
        WM_RBUTTONDOWN => "right-down",
        WM_MOUSEWHEEL => "wheel",
        WM_CHAR => "char",
        WM_KEYDOWN => "key",
        // SAFETY: The arguments are passed on as they came.
        _ => return unsafe { DefWindowProcW(window, kind, word, long) },
    };
    let mut at = POINT {
        x: i32::from(long.0 as i16),
        y: i32::from((long.0 >> 16) as i16),
    };
    if name.contains('-') {
        // SAFETY: The window exists while it handles a message, and `at` is writable.
        let _ = unsafe { ClientToScreen(window, &mut at) };
    }
    // SAFETY: The call only reads what came with the current message.
    let marker = unsafe { GetMessageExtraInfo() }.0;
    say(&format!("{name} {} {} {} {marker}", word.0, at.x, at.y));
    LRESULT(0)
}

#[test]
#[ignore = "the window that the other tests drive, in a process of its own"]
fn target_window() {
    let (x, y, width, height) = PLACE;
    // SAFETY: The class and its window belong to this thread, which handles their messages until it is ended.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(None).expect("module");
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(target),
            hInstance: module.into(),
            lpszClassName: w!("LatticeTarget"),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&class), 0);
        let window = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("LatticeTarget"),
            w!("target"),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(module.into()),
            None,
        )
        .expect("window");
        // WHY: Windows only lets the program that gave the last input come to the front.
        press_key(ALT, 0, KEYBD_EVENT_FLAGS(0));
        press_key(ALT, 0, KEYEVENTF_KEYUP);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(Some(window));
        say("ready");
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

struct Target {
    child: Child,
    lines: Receiver<String>,
}

impl Target {
    fn open() -> Self {
        let mut child = Command::new(std::env::current_exe().expect("own program"))
            .args(["--ignored", "--exact", "target_window", "--nocapture"])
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
        let deadline = Instant::now() + Duration::from_secs(5);
        while desktop().front().map(|front| front.process.pid).ok() != Some(target.child.id()) {
            assert!(
                Instant::now() < deadline,
                "the target never came to the front"
            );
            thread::sleep(Duration::from_millis(50));
        }
        target
    }

    /// The numbers of the next line that starts with `name`.
    fn wait(&self, name: &str) -> Vec<i64> {
        let deadline = Instant::now() + Duration::from_secs(10);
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

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn desktop() -> WindowsDesktop {
    let inspector = UiaInspector::new().expect("inspector");
    WindowsDesktop::new(inspector.cache()).expect("desktop")
}

fn logical(at: Pixel) -> LogicalPoint {
    let monitors = display::monitors().expect("monitors");
    let spot = lattice_control_core::coords::PixelRect {
        x: at.x,
        y: at.y,
        width: 1,
        height: 1,
    };
    geometry::logical_rect(&monitors, spot)
        .expect("rect")
        .center()
}

fn try_act(desktop: &WindowsDesktop, event: &InputEvent, at: LogicalPoint) -> HarnessResult<()> {
    let displays: Vec<_> = display::monitors()
        .expect("monitors")
        .iter()
        .map(|monitor| monitor.display())
        .collect();
    let shown =
        lattice_control_core::coords::resolve_display(&displays, None, at).expect("display");
    let ledger = HeldInputLedger::default();
    let holds = Holds::new(&ledger, 1, &|| 1);
    let done = desktop.actuate(event, &shown, &holds, &|| true);
    assert!(ledger.held().is_empty());
    done
}

fn act(desktop: &WindowsDesktop, event: &InputEvent, at: LogicalPoint) {
    try_act(desktop, event, at).expect("event");
}

#[test]
#[ignore = "needs `target_window` running as administrator, and rights of its own that are ordinary"]
fn a_window_of_an_administrator_is_never_driven() {
    let _alone = alone();
    let own = process::integrity(std::process::id()).expect("own rights");
    assert!(own < HIGH, "the test itself has too many rights: {own:#x}");
    let (x, y) = (333, 271);
    let at = logical(Pixel { x, y });
    let desktop = desktop();
    let seen = desktop.windows_at(&[at]).expect("window");
    assert_eq!(process::integrity(seen[0].process.pid), Some(HIGH));
    let click = InputEvent::Click {
        at,
        button: MouseButton::Left,
        count: 1,
    };
    let refused = try_act(&desktop, &click, at).expect_err("the click must be refused");
    assert!(
        format!("{refused:?}").contains(Barrier::Elevated.reason()),
        "{refused:?}"
    );
}

#[test]
#[ignore = "drives the live desktop"]
fn clicks_land_on_the_pixel_and_carry_the_marker() {
    let _alone = alone();
    clicks_land();
}

#[test]
#[ignore = "drives the live desktop and changes its scale"]
fn clicks_land_on_the_pixel_at_every_scale() {
    let _alone = alone();
    let scales = scale::Scales::of_first_monitor();
    let mut tried = Vec::new();
    for percent in scales.offered() {
        scales.set(percent);
        let shown = display::monitors().expect("monitors")[0].dpi * 100 / 96;
        assert_eq!(shown, percent);
        clicks_land();
        tried.push(percent);
    }
    println!("clicks were right within a pixel at {tried:?} percent");
    assert!(tried.len() > 1, "only one scale could be tried: {tried:?}");
}

fn clicks_land() {
    let target = Target::open();
    let desktop = desktop();
    for (x, y) in [(210, 160), (333, 271), (598, 448)] {
        let at = logical(Pixel { x, y });
        let seen = desktop.windows_at(&[at]).expect("window");
        assert_eq!(seen[0].process.pid, target.child.id());
        let click = InputEvent::Click {
            at,
            button: MouseButton::Left,
            count: 1,
        };
        act(&desktop, &click, at);
        let down = target.wait("left-down");
        assert!(
            (down[1] - x).abs() <= 1 && (down[2] - y).abs() <= 1,
            "{down:?}"
        );
        assert_eq!(down[3], desktop.marker());
        target.wait("left-up");
        thread::sleep(Duration::from_millis(600));
    }
}

#[test]
#[ignore = "drives the live desktop"]
fn text_chords_and_the_wheel_arrive() {
    let _alone = alone();
    let target = Target::open();
    let desktop = desktop();
    let at = logical(Pixel { x: 300, y: 300 });
    let text = InputEvent::Type {
        text: "a한😀".into(),
    };
    act(&desktop, &text, at);
    for unit in "a한😀".encode_utf16() {
        assert_eq!(target.wait("char")[0], i64::from(unit));
    }
    let chord = InputEvent::Key {
        chord: vec!["ctrl".into(), "z".into()],
    };
    act(&desktop, &chord, at);
    let keys = [target.wait("key")[0], target.wait("key")[0]];
    assert_eq!(keys, [0x11, 0x5A]);
    act(&desktop, &InputEvent::Scroll { at, dx: 0, dy: 3 }, at);
    assert_eq!(target.wait("wheel")[0] >> 16, 120);
}

fn press_key(key: u16, marker: usize, flags: KEYBD_EVENT_FLAGS) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(key),
                dwExtraInfo: marker,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    // SAFETY: The input is complete and its size is given.
    assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
}

#[test]
#[ignore = "drives the live desktop"]
fn the_watch_reports_markers_and_the_guard_lets_go() {
    let _alone = alone();
    let _target = Target::open();
    let (send, seen) = channel();
    let send = Mutex::new(send);
    let _watch = watch::watch_person(Arc::new(move |marker| {
        let _ = send.lock().expect("lock").send(marker);
    }))
    .expect("watch");
    let mut hands = Hands::new().expect("hands");
    press_key(0x41, 77, KEYBD_EVENT_FLAGS(0));
    let marker = seen.recv_timeout(Duration::from_secs(3)).expect("marker");
    assert_eq!(marker, 77);
    let held = HeldInput {
        slot: 0,
        gesture: Gesture::Key,
        code: 0x41,
        posted: true,
        x: 0.0,
        y: 0.0,
    };
    assert!(hands.is_down(&held));
    assert!(!hands.is_physically_down(&held));
    assert!(hands.release(&held));
    assert!(!hands.is_down(&held));
}

#[test]
#[ignore = "drives the live desktop"]
fn a_process_is_known_by_its_start_and_ended_only_with_it() {
    let _alone = alone();
    let mut target = Target::open();
    let pid = target.child.id();
    let start = process::started(pid).expect("start");
    let mut hands = Hands::new().expect("hands");
    assert!(hands.end_worker(pid, start + 1));
    assert!(target.child.try_wait().expect("state").is_none());
    assert!(hands.end_worker(pid, start));
    assert!(target.child.wait().expect("ended").code().is_some());
}

fn question() -> Question {
    Question::Action(Box::new(ConsentRequest {
        action_digest: [0; 32],
        app: "notepad.exe".into(),
        origin: None,
        document_id: "Draft".into(),
        fields: vec![FieldValue {
            name: "type".into(),
            value: "안녕하세요".into(),
        }],
        evidence: vec!["You asked for a greeting.".into()],
        asked_at: BootMs::new([0; 16], 0),
    }))
}

/// The panel that this program shows. Other programs have dialogs of the same kind.
fn panel() -> Option<HWND> {
    let mut last = None;
    loop {
        // SAFETY: The call takes plain values and only reads window state.
        let found = unsafe { FindWindowExW(None, last, w!("#32770"), None) }.ok()?;
        let mut pid = 0;
        // SAFETY: `pid` is writable.
        unsafe { GetWindowThreadProcessId(found, Some(&mut pid)) };
        if pid == std::process::id() {
            return Some(found);
        }
        last = Some(found);
    }
}

/// Presses the part `id` of the panel, as a program does it.
fn press_button(id: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let button = loop {
        // SAFETY: The call takes plain values and only reads window state.
        let found = panel().and_then(|panel| unsafe { GetDlgItem(Some(panel), id) }.ok());
        match found {
            Some(button) => break button,
            None => assert!(Instant::now() < deadline, "no panel"),
        }
        thread::sleep(Duration::from_millis(20));
    };
    thread::sleep(Duration::from_millis(700));
    let mut place = RECT::default();
    // SAFETY: `place` is writable, every input is complete and its size is given.
    unsafe {
        GetWindowRect(button, &mut place).expect("button");
        let middle = Pixel {
            x: i64::from((place.left + place.right) / 2),
            y: i64::from((place.top + place.bottom) / 2),
        };
        let screen = PixelRect {
            x: i64::from(GetSystemMetrics(SM_XVIRTUALSCREEN)),
            y: i64::from(GetSystemMetrics(SM_YVIRTUALSCREEN)),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).unsigned_abs(),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).unsigned_abs(),
        };
        let (dx, dy) = geometry::absolute(screen, middle).expect("place");
        let click = [
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP,
        ]
        .map(|flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        });
        assert_eq!(SendInput(&click[..1], size_of::<INPUT>() as i32), 1);
        thread::sleep(Duration::from_millis(50));
        let mut pointer = POINT::default();
        GetCursorPos(&mut pointer).expect("pointer");
        let under = WindowFromPoint(pointer);
        assert_eq!(
            under,
            button,
            "at {pointer:?} the button at {place:?} is covered by {}, and {} is in front",
            about(under),
            about(front_window())
        );
        assert_eq!(SendInput(&click[1..], size_of::<INPUT>() as i32), 2);
    }
}

fn title(window: HWND) -> String {
    let mut text = [0u16; 256];
    // SAFETY: The buffer is writable and its size is given.
    let used = unsafe { GetWindowTextW(window, &mut text) };
    format!(
        "{:?}",
        String::from_utf16_lossy(&text[..usize::try_from(used).unwrap_or(0)])
    )
}

/// The kind, title, place and program of a window and of the one that it is a part of.
fn about(window: HWND) -> String {
    // SAFETY: The call takes plain values and only reads window state.
    let whole = unsafe { GetAncestor(window, GA_ROOT) };
    let one = |window: HWND| {
        let (mut kind, mut place, mut pid) = ([0u16; 256], RECT::default(), 0);
        // SAFETY: The buffers are writable, and the size of `kind` is given.
        let used = unsafe {
            let _ = GetWindowRect(window, &mut place);
            GetWindowThreadProcessId(window, Some(&mut pid));
            GetClassNameW(window, &mut kind)
        };
        let kind = String::from_utf16_lossy(&kind[..usize::try_from(used).unwrap_or(0)]);
        format!("{kind} {} {place:?} of process {pid}", title(window))
    };
    format!("[{} in {}]", one(window), one(whole))
}

/// Waits until the panel has the keyboard. Until it is pressed it only lies on top, so that nobody
/// answers it while typing elsewhere.
fn wait_for_panel() {
    let deadline = Instant::now() + Duration::from_secs(5);
    while panel() != Some(front_window()) {
        assert!(
            Instant::now() < deadline,
            "no panel in front, but {}",
            title(front_window())
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn front_window() -> HWND {
    // SAFETY: The call takes nothing and only reads window state.
    unsafe { GetForegroundWindow() }
}

#[test]
#[ignore = "drives the live desktop"]
fn a_program_that_presses_the_panel_is_not_taken_for_a_person() {
    let _alone = alone();
    // WHY: Windows lets no program press anything while a window of an administrator is in front.
    let _ordinary = Target::open();
    let asked = thread::spawn(|| desktop().ask(&question()));
    press_button(100);
    let answer = asked.join().expect("thread").expect("answer");
    assert!(answer.approved);
    assert_eq!(answer.input, InputOrigin::Own);
    let asked = thread::spawn(|| desktop().ask(&question()));
    press_button(2);
    assert!(!asked.join().expect("thread").expect("answer").approved);
}

#[test]
#[ignore = "drives the live desktop"]
fn return_refuses() {
    let _alone = alone();
    // WHY: Windows lets no program press anything while a window of an administrator is in front.
    let _ordinary = Target::open();
    let asked = thread::spawn(|| desktop().ask(&question()));
    press_button(101);
    wait_for_panel();
    press_key(0x0D, 0, KEYBD_EVENT_FLAGS(0));
    press_key(0x0D, 0, KEYEVENTF_KEYUP);
    assert!(!asked.join().expect("thread").expect("answer").approved);
}

#[test]
#[ignore = "drives the live desktop"]
fn every_monitor_is_read_in_its_own_pixels() {
    let _alone = alone();
    let screen = ScreenCapture::new().expect("capture");
    for display in screen.displays().expect("monitors") {
        let native = PixelRect {
            x: 0,
            y: 0,
            width: display.pixel_width,
            height: display.pixel_height,
        };
        let frame = screen
            .grab(&GrabPlan {
                region: display.logical,
                native,
                width: native.width,
                height: native.height,
                app_bundle_id: None,
                display,
            })
            .expect("frame");
        assert_eq!((frame.width, frame.height), (native.width, native.height));
        assert!(frame.rgba.iter().any(|part| *part != frame.rgba[0]));
    }
}
