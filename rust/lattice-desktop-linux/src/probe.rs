//! Looks at the session once, when the program starts. Whatever is missing is
//! reported and never stops the program.

use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Duration;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};
use zbus::zvariant::OwnedValue;

use crate::bus;
use crate::caps::{Compositor, RemoteDesktop, ScreenCast, Tree, WaylandFacts};
use crate::report::{Report, Session};
use crate::x11::server::{is_wayland, shared};

/// How long the desktop may take to say what it offers.
const DESKTOP_WAIT: Duration = Duration::from_secs(3);
/// How long the portal may take. The first question starts it.
const PORTAL_WAIT: Duration = Duration::from_secs(8);
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PIPEWIRE: &std::ffi::CStr = c"libpipewire-0.3.so.0";

/// Finds out what the desktop of this session allows.
pub struct LinuxDesktopProbe {
    session_type: Option<String>,
    desktop: String,
    wayland: Option<String>,
    x11: Option<String>,
}

impl LinuxDesktopProbe {
    /// Takes what the session told this program when it started it.
    pub fn from_env() -> Self {
        let named = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            session_type: named("XDG_SESSION_TYPE"),
            desktop: named("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            wayland: named("WAYLAND_DISPLAY"),
            x11: named("DISPLAY"),
        }
    }

    /// Asks every part at the same time. Takes a few seconds at most, also when
    /// a part never answers.
    pub fn run(&self) -> Report {
        let on_wayland = is_wayland(self.session_type.as_deref(), self.wayland.as_deref());
        if !on_wayland && self.x11.is_none() {
            return Report::new(Session::None, false);
        }
        let services = within(PORTAL_WAIT + bus::ANSWER, move || services(on_wayland));
        let globals = if on_wayland {
            within(DESKTOP_WAIT, globals).wait()
        } else {
            None
        };
        let services = services.wait().flatten();
        let has_bus = services.is_some();
        let services = services.unwrap_or_default();
        let session = match globals.flatten() {
            Some(globals) => Session::Wayland(WaylandFacts {
                compositor: Compositor::recognize(&self.desktop, &globals),
                screen_cast: services.screen_cast,
                remote_desktop: services.remote_desktop,
                shortcuts: services.shortcuts,
                layer_shell: globals.iter().any(|name| name == "zwlr_layer_shell_v1"),
                pipewire: pipewire(),
                tree: services.tree,
            }),
            None if on_wayland || shared().is_err() => Session::Silent,
            None => Session::X11 {
                tree: services.tree,
            },
        };
        Report::new(session, has_bus)
    }
}

/// Work on a thread of its own whose answer is waited for only so long.
struct Waiting<T> {
    limit: std::time::Instant,
    answer: std::sync::mpsc::Receiver<T>,
}

fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Waiting<T> {
    let (send, answer) = sync_channel(1);
    let started = thread::Builder::new()
        .name("desktop-probe".into())
        .spawn(move || send.send(work()));
    drop(started);
    Waiting {
        limit: std::time::Instant::now() + limit,
        answer,
    }
}

impl<T> Waiting<T> {
    fn wait(self) -> Option<T> {
        let left = self
            .limit
            .saturating_duration_since(std::time::Instant::now());
        self.answer.recv_timeout(left).ok()
    }
}

struct Globals;

impl Dispatch<WlRegistry, GlobalListContents> for Globals {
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

/// The names of everything that the compositor offers to this program.
fn globals() -> Option<Vec<String>> {
    let desktop = Connection::connect_to_env().ok()?;
    let (list, _queue) = registry_queue_init::<Globals>(&desktop).ok()?;
    let mut names: Vec<String> = list
        .contents()
        .clone_list()
        .into_iter()
        .map(|global| global.interface)
        .collect();
    names.sort_unstable();
    Some(names)
}

struct Services {
    screen_cast: Option<ScreenCast>,
    remote_desktop: Option<RemoteDesktop>,
    shortcuts: Option<u32>,
    tree: Tree,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            screen_cast: None,
            remote_desktop: None,
            shortcuts: None,
            tree: Tree::Missing,
        }
    }
}

/// What the programs on the session bus offer, or nothing without a bus.
fn services(portals: bool) -> Option<Services> {
    let runtime = bus::runtime().ok()?;
    runtime.block_on(async {
        let bus = bus::session_within(PORTAL_WAIT).await.ok()?;
        let tree = tree(&bus);
        if !portals {
            return Some(Services {
                tree: tree.await,
                ..Services::default()
            });
        }
        let (portals, tree) = tokio::join!(portals_of(&bus), tree);
        Some(Services { tree, ..portals })
    })
}

async fn portals_of(bus: &zbus::Connection) -> Services {
    let ask = |interface: &'static str, name: &'static str| async move {
        number(bus, interface, name).await
    };
    let cast = "org.freedesktop.portal.ScreenCast";
    let remote = "org.freedesktop.portal.RemoteDesktop";
    let shortcuts = "org.freedesktop.portal.GlobalShortcuts";
    let answers = bus::all([
        ask(cast, "version"),
        ask(cast, "AvailableSourceTypes"),
        ask(cast, "AvailableCursorModes"),
        ask(remote, "version"),
        ask(remote, "AvailableDeviceTypes"),
        ask(shortcuts, "version"),
    ])
    .await;
    let answer = |index: usize| answers.get(index).copied().flatten();
    Services {
        screen_cast: answer(0).map(|version| ScreenCast {
            version,
            sources: answer(1).unwrap_or(0),
            cursors: answer(2).unwrap_or(0),
        }),
        remote_desktop: answer(3).map(|version| RemoteDesktop {
            version,
            devices: answer(4).unwrap_or(0),
        }),
        shortcuts: answer(5),
        tree: Tree::Missing,
    }
}

async fn number(bus: &zbus::Connection, interface: &str, name: &str) -> Option<u32> {
    let value: OwnedValue = bus
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, name),
        )
        .await
        .ok()?
        .body()
        .deserialize()
        .ok()?;
    u32::try_from(value).ok()
}

/// Looks at the accessibility bus without turning anything on.
async fn tree(bus: &zbus::Connection) -> Tree {
    let ask = |interface: &'static str, method: &'static str| async move {
        bus.call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some(interface),
            method,
            &(),
        )
        .await
        .ok()
    };
    let address = ask("org.a11y.Bus", "GetAddress").await;
    let known = address.is_some_and(|reply| {
        reply
            .body()
            .deserialize::<String>()
            .is_ok_and(|address| !address.is_empty())
    });
    if !known {
        return Tree::Missing;
    }
    let status = bus
        .call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.a11y.Status", "IsEnabled"),
        )
        .await
        .ok()
        .and_then(|reply| reply.body().deserialize::<OwnedValue>().ok())
        .and_then(|value| bool::try_from(value).ok());
    if status == Some(true) {
        Tree::Full
    } else {
        Tree::Partial
    }
}

/// Whether the library that reads shared windows can be loaded.
fn pipewire() -> bool {
    // SAFETY: the name is a C string and the library runs only its own start code.
    let library = unsafe { libc::dlopen(PIPEWIRE.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
    !library.is_null()
}
