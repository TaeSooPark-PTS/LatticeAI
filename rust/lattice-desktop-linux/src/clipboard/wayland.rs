//! Copies on a Wayland compositor that tells programs about them.

use std::io::{pipe, Read};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use lattice_harness_api::{HarnessError, HarnessResult};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{
    delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::ext::data_control::v1::client as ext;
use wayland_protocols_wlr::data_control::v1::client as wlr;
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self as toplevel, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self as toplevels, ZwlrForeignToplevelManagerV1,
};

use super::{is_private, readable, Board, LONGEST, PATIENCE};
use crate::atspi::Windows;
use crate::process;

/// The kinds of a copy that hold its text, the best one first.
const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
const ACTIVATED: u32 = 2;
/// How long the window in front is believed to stay there when asking is slow.
const STAYS: Duration = Duration::from_secs(1);

fn failed<E: std::fmt::Display>(error: E) -> HarnessError {
    HarnessError::backend("wayland", format!("follow the clipboard: {error}"), true)
}

/// What a program offers, with the names of its kinds.
type Kinds = Arc<Mutex<Vec<String>>>;

#[derive(Clone)]
enum Offer {
    Ext(ext::ext_data_control_offer_v1::ExtDataControlOfferV1, Kinds),
    Wlr(
        wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
        Kinds,
    ),
}

impl Offer {
    fn kinds(&self) -> MutexGuard<'_, Vec<String>> {
        let (Self::Ext(_, kinds) | Self::Wlr(_, kinds)) = self;
        kinds.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn receive(&self, kind: &str, into: impl AsFd) {
        match self {
            Self::Ext(offer, _) => offer.receive(kind.into(), into.as_fd()),
            Self::Wlr(offer, _) => offer.receive(kind.into(), into.as_fd()),
        }
    }

    fn destroy(&self) {
        match self {
            Self::Ext(offer, _) => offer.destroy(),
            Self::Wlr(offer, _) => offer.destroy(),
        }
    }
}

struct Shown {
    window: ZwlrForeignToplevelHandleV1,
    app: String,
    active: bool,
}

#[derive(Default)]
struct Desk {
    copies: i64,
    offer: Option<Offer>,
    shown: Vec<Shown>,
    gone: bool,
}

impl Desk {
    fn copied(&mut self, offer: Option<Offer>) {
        self.copies += 1;
        if let Some(earlier) = std::mem::replace(&mut self.offer, offer) {
            earlier.destroy();
        }
    }
}

#[derive(Clone, Default)]
struct Events(Arc<Mutex<Desk>>);

impl Events {
    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Tells which window is in front.
enum Front {
    /// The compositor lists its windows.
    Listed,
    /// The programs describe their windows.
    Asked {
        windows: Windows,
        last: Option<(Instant, i64, Option<String>)>,
    },
    Unknown,
}

pub(super) struct Copied {
    desktop: Connection,
    events: Events,
    front: Front,
    reading: Arc<AtomicBool>,
}

impl Copied {
    pub(super) fn open() -> HarnessResult<Self> {
        let desktop = Connection::connect_to_env().map_err(failed)?;
        let (globals, mut queue) = registry_queue_init::<Events>(&desktop).map_err(failed)?;
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).map_err(failed)?;
        let bound = globals.bind(&handle, 1..=1, ());
        if let Ok(manager) = bound {
            let manager: ext::ext_data_control_manager_v1::ExtDataControlManagerV1 = manager;
            manager.get_data_device(&seat, &handle, ());
        } else {
            let manager: wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 =
                globals.bind(&handle, 1..=1, ()).map_err(failed)?;
            manager.get_data_device(&seat, &handle, ());
        }
        let front = if globals
            .bind::<ZwlrForeignToplevelManagerV1, _, _>(&handle, 1..=1, ())
            .is_ok()
        {
            Front::Listed
        } else {
            Windows::open().map_or(Front::Unknown, |windows| Front::Asked {
                windows,
                last: None,
            })
        };
        let events = Events::default();
        let mut heard = events.clone();
        queue.roundtrip(&mut heard).map_err(failed)?;
        thread::Builder::new()
            .name("lattice-copies".into())
            .spawn(move || {
                while !heard.desk().gone && queue.blocking_dispatch(&mut heard).is_ok() {}
                heard.desk().gone = true;
            })
            .map_err(failed)?;
        Ok(Self {
            desktop,
            events,
            front,
            reading: Arc::default(),
        })
    }
}

impl Board for Copied {
    fn change(&mut self) -> HarnessResult<i64> {
        let desk = self.events.desk();
        if desk.gone {
            return Err(failed("the compositor is gone"));
        }
        Ok(desk.copies)
    }

    fn front(&mut self) -> Option<String> {
        let desk = self.events.desk();
        match &mut self.front {
            Front::Listed => desk
                .shown
                .iter()
                .find(|shown| shown.active)
                .map(|shown| shown.app.clone()),
            Front::Asked { windows, last } => {
                let copies = desk.copies;
                drop(desk);
                if let Some((when, seen, app)) = last {
                    if when.elapsed() < STAYS && *seen == copies {
                        return app.clone();
                    }
                }
                let app = windows
                    .shown()
                    .ok()
                    .and_then(|all| all.into_iter().find(|window| window.active))
                    .map(|window| process::app_id(window.pid));
                *last = Some((Instant::now(), copies, app.clone()));
                app
            }
            Front::Unknown => None,
        }
    }

    fn text(&mut self) -> HarnessResult<Option<String>> {
        let Some(offer) = self.events.desk().offer.clone() else {
            return Ok(None);
        };
        let kind = {
            let kinds = offer.kinds();
            if is_private(kinds.iter().map(String::as_str)) {
                return Ok(None);
            }
            TEXT.into_iter()
                .find(|kind| kinds.iter().any(|offered| offered == kind))
        };
        let Some(kind) = kind else {
            return Ok(None);
        };
        if self.reading.swap(true, Ordering::SeqCst) {
            return Ok(None);
        }
        let (output, input) = pipe().map_err(failed)?;
        offer.receive(kind, &input);
        self.desktop.flush().map_err(failed)?;
        drop(input);
        let (send, answer) = channel();
        let reading = self.reading.clone();
        // WHY: a program that never closes its end holds this thread, not the caller.
        thread::Builder::new()
            .name("lattice-copied".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let read = output.take(LONGEST as u64 + 1).read_to_end(&mut bytes);
                reading.store(false, Ordering::SeqCst);
                let _ = send.send(read.is_ok().then_some(bytes));
            })
            .map_err(failed)?;
        Ok(answer
            .recv_timeout(PATIENCE)
            .ok()
            .flatten()
            .and_then(readable))
    }
}

impl Drop for Copied {
    fn drop(&mut self) {
        self.events.desk().gone = true;
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

macro_rules! copies {
    ($kind:ident, $version:ident, $device:ident::$Device:ident, $offer:ident::$Offer:ident) => {
        impl Dispatch<$version::$device::$Device, ()> for Events {
            fn event(
                events: &mut Self,
                _: &$version::$device::$Device,
                event: $version::$device::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $version::$device::Event::Selection { id } => {
                        let offer = id.and_then(|offer| {
                            let kinds = offer.data::<Kinds>()?.clone();
                            Some(Offer::$kind(offer, kinds))
                        });
                        events.desk().copied(offer);
                    }
                    $version::$device::Event::PrimarySelection { id: Some(offer) } => {
                        offer.destroy();
                    }
                    $version::$device::Event::Finished => events.desk().gone = true,
                    _ => {}
                }
            }

            event_created_child!(Events, $version::$device::$Device, [
                $version::$device::EVT_DATA_OFFER_OPCODE => ($version::$offer::$Offer, Kinds::default()),
            ]);
        }

        impl Dispatch<$version::$offer::$Offer, Kinds> for Events {
            fn event(
                _: &mut Self,
                _: &$version::$offer::$Offer,
                event: $version::$offer::Event,
                kinds: &Kinds,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $version::$offer::Event::Offer { mime_type } = event {
                    kinds
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(mime_type);
                }
            }
        }
    };
}

copies!(
    Ext,
    ext,
    ext_data_control_device_v1::ExtDataControlDeviceV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1
);
copies!(
    Wlr,
    wlr,
    zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
    zwlr_data_control_offer_v1::ZwlrDataControlOfferV1
);

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: toplevels::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let toplevels::Event::Toplevel { toplevel } = event {
            events.desk().shown.push(Shown {
                window: toplevel,
                app: String::new(),
                active: false,
            });
        }
    }

    event_created_child!(Events, ZwlrForeignToplevelManagerV1, [
        toplevels::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for Events {
    fn event(
        events: &mut Self,
        window: &ZwlrForeignToplevelHandleV1,
        event: toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut desk = events.desk();
        let Some(place) = desk.shown.iter().position(|shown| shown.window == *window) else {
            return;
        };
        match event {
            toplevel::Event::AppId { app_id } => desk.shown[place].app = app_id,
            toplevel::Event::State { state } => {
                desk.shown[place].active = state
                    .as_chunks()
                    .0
                    .iter()
                    .any(|state| u32::from_ne_bytes(*state) == ACTIVATED);
            }
            toplevel::Event::Closed => {
                desk.shown.remove(place);
                window.destroy();
            }
            _ => {}
        }
    }
}

delegate_noop!(Events: ignore WlSeat);
delegate_noop!(Events: ext::ext_data_control_manager_v1::ExtDataControlManagerV1);
delegate_noop!(Events: wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1);
