//! Copies texts as another program would, on the X server or the compositor
//! that the environment names, and reads them back.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{channel, Sender};
use std::thread;
use std::time::{Duration, Instant};

use lattice_desktop_linux::clipboard::Copies;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{delegate_noop, event_created_child, Dispatch, QueueHandle};
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_device_v1::{
    self, ZwlrDataControlDeviceV1,
};
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_source_v1::{
    self, ZwlrDataControlSourceV1,
};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, PropMode,
    SelectionNotifyEvent, WindowClass, SELECTION_NOTIFY_EVENT,
};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

const SOON: Duration = Duration::from_secs(5);
const TEXT: &str = "번역 계약 초안은 금요일까지";
const HINT: &str = "x-kde-passwordManagerHint";

type Copy = Vec<(&'static str, Vec<u8>)>;

fn next(copies: &Copies, after: i64) -> i64 {
    let deadline = Instant::now() + SOON;
    loop {
        let change = copies.change().expect("a desktop that tells about copies");
        if change > after {
            return change;
        }
        assert!(Instant::now() < deadline, "no copy was noticed");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Copies one thing after the other and checks what is read of each.
fn read_back(copies: &Copies, copy: &Sender<Copy>, plain: &'static str) {
    let mut change = copies.change().expect("a desktop that tells about copies");
    let mut copied = |what: Copy| {
        copy.send(what).expect("the other program");
        change = next(copies, change);
        thread::sleep(Duration::from_millis(100));
        copies.text()
    };
    let text = || TEXT.as_bytes().to_vec();
    assert_eq!(copied(vec![(plain, text())]).as_deref(), Some(TEXT));
    assert_eq!(copied(vec![("image/png", vec![1, 2, 3])]), None);
    assert_eq!(
        copied(vec![
            (plain, b"hunter2".to_vec()),
            (HINT, b"secret".to_vec())
        ]),
        None
    );
    assert_eq!(copied(vec![(plain, vec![b'a'; 300 * 1024])]), None);
    assert_eq!(copied(vec![(plain, vec![0xff, 0xfe])]), None);
    assert_eq!(copied(vec![(plain, text())]).as_deref(), Some(TEXT));
}

fn x11_program() -> Sender<Copy> {
    let (send, wanted) = channel::<Copy>();
    let (ready, started) = channel();
    thread::spawn(move || {
        let (x, screen) = x11rb::connect(None).unwrap();
        let root = x.setup().roots[screen].root;
        let window = x.generate_id().unwrap();
        x.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            40,
            40,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )
        .unwrap();
        x.map_window(window).unwrap();
        x.sync().unwrap();
        while !matches!(x.wait_for_event().unwrap(), Event::MapNotify(_)) {}
        let atom = |name: &str| {
            let asked = x.intern_atom(false, name.as_bytes()).unwrap();
            asked.reply().unwrap().atom
        };
        // WHY: a window manager takes the focus back from a program that does not ask it.
        let ask =
            ClientMessageEvent::new(32, window, atom("_NET_ACTIVE_WINDOW"), [2_u32, 0, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        let active = atom("_NET_ACTIVE_WINDOW");
        let deadline = Instant::now() + SOON;
        // WHY: a window manager that is still taking the window in can let the first request go.
        while Instant::now() < deadline {
            x.send_event(false, root, mask, ask).unwrap();
            x.sync().unwrap();
            thread::sleep(Duration::from_millis(100));
            let front = x
                .get_property(false, root, active, AtomEnum::WINDOW, 0, 1)
                .unwrap()
                .reply()
                .unwrap();
            if front.value32().and_then(|mut all| all.next()) == Some(window) {
                break;
            }
        }
        ready.send(()).unwrap();
        let (clipboard, targets) = (atom("CLIPBOARD"), atom("TARGETS"));
        let mut kinds: Vec<(u32, Vec<u8>)> = Vec::new();
        loop {
            match wanted.recv_timeout(Duration::from_millis(5)) {
                Ok(copy) => {
                    kinds = copy
                        .into_iter()
                        .map(|(name, bytes)| (atom(name), bytes))
                        .collect();
                    x.set_selection_owner(window, clipboard, CURRENT_TIME)
                        .unwrap();
                    x.sync().unwrap();
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return,
            }
            while let Some(event) = x.poll_for_event().unwrap() {
                let Event::SelectionRequest(asked) = event else {
                    continue;
                };
                let given = if asked.target == targets {
                    let names: Vec<u32> = kinds.iter().map(|(kind, _)| *kind).collect();
                    x.change_property32(
                        PropMode::REPLACE,
                        asked.requestor,
                        asked.property,
                        AtomEnum::ATOM,
                        &names,
                    )
                    .unwrap();
                    true
                } else if let Some((kind, bytes)) =
                    kinds.iter().find(|(kind, _)| *kind == asked.target)
                {
                    x.change_property8(
                        PropMode::REPLACE,
                        asked.requestor,
                        asked.property,
                        *kind,
                        bytes,
                    )
                    .unwrap();
                    true
                } else {
                    false
                };
                let answer = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: asked.time,
                    requestor: asked.requestor,
                    selection: asked.selection,
                    target: asked.target,
                    property: if given { asked.property } else { NONE },
                };
                x.send_event(false, asked.requestor, EventMask::NO_EVENT, answer)
                    .unwrap();
                x.sync().unwrap();
            }
        }
    });
    started.recv_timeout(SOON).unwrap();
    send
}

struct Program;

impl Dispatch<WlRegistry, GlobalListContents> for Program {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &wayland_client::Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlSourceV1, Copy> for Program {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        copy: &Copy,
        _: &wayland_client::Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_source_v1::Event::Send { mime_type, fd } = event {
            let bytes = copy
                .iter()
                .find(|(kind, _)| *kind == mime_type)
                .map(|(_, bytes)| bytes.clone())
                .unwrap_or_default();
            thread::spawn(move || {
                let _ = File::from(fd).write_all(&bytes);
            });
        }
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for Program {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        _: zwlr_data_control_device_v1::Event,
        (): &(),
        _: &wayland_client::Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Program, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

delegate_noop!(Program: ignore WlSeat);
delegate_noop!(Program: ignore ZwlrDataControlOfferV1);
delegate_noop!(Program: ZwlrDataControlManagerV1);

fn wayland_program() -> Sender<Copy> {
    let (send, wanted) = channel::<Copy>();
    thread::spawn(move || {
        let desktop = wayland_client::Connection::connect_to_env().unwrap();
        let (globals, mut queue) = registry_queue_init::<Program>(&desktop).unwrap();
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
        let manager: ZwlrDataControlManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let device = manager.get_data_device(&seat, &handle, ());
        loop {
            match wanted.recv_timeout(Duration::from_millis(5)) {
                Ok(copy) => {
                    let source = manager.create_data_source(&handle, copy.clone());
                    for (kind, _) in copy {
                        source.offer(kind.into());
                    }
                    device.set_selection(Some(&source));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return,
            }
            queue.roundtrip(&mut Program).unwrap();
        }
    });
    send
}

#[test]
#[ignore = "copies on the live X server"]
fn copies_on_an_x_server_are_read_and_marked_ones_are_not() {
    let program = x11_program();
    let copies = Copies::default();
    assert!(copies.is_ready());
    read_back(&copies, &program, "UTF8_STRING");
    let deadline = Instant::now() + SOON;
    let mut front = copies.front();
    while !front
        .as_ref()
        .is_some_and(|front| front.starts_with("clipboard"))
    {
        assert!(Instant::now() < deadline, "{front:?} has the focus");
        thread::sleep(Duration::from_millis(20));
        front = copies.front();
    }
}

#[test]
#[ignore = "copies on the live compositor"]
fn copies_on_a_compositor_are_read_and_marked_ones_are_not() {
    let program = wayland_program();
    let copies = Copies::default();
    assert!(copies.is_ready());
    read_back(&copies, &program, "text/plain;charset=utf-8");
}
