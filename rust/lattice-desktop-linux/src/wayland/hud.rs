//! A badge that shows that a window is shared, and when the assistant acts in
//! it. Closing it ends the sharing.
//!
//! Only the shared window is ever in a picture, so the badge is in none.

use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use lattice_harness_api::{HarnessError, HarnessResult};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    Layer, ZwlrLayerShellV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1,
};

use crate::caps::Overlay;
use crate::ring;

const EDGE: u32 = 64;
const MARGIN: i32 = 12;
const BACK: u32 = 0xff20_2124;
const RESTING: u32 = 0xff9a_a0a6;
const ACTING: u32 = 0xffff_7a1a;
const TITLE: &str = "Lattice AI";
const NAME: &str = "lattice-ai";

type Listener = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shared {
    ended: AtomicBool,
    acting: AtomicBool,
    ready: AtomicBool,
    on_close: Mutex<Option<Listener>>,
}

impl Shared {
    fn close(&self) {
        let listener = self.on_close.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = listener.as_ref() {
            listener();
        }
    }
}

/// What is drawn while the assistant rests and while it acts.
#[derive(Clone)]
struct Look {
    surface: WlSurface,
    resting: WlBuffer,
    acting: WlBuffer,
}

impl Look {
    fn draw(&self, acting: bool) {
        let buffer = if acting { &self.acting } else { &self.resting };
        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage(0, 0, EDGE as i32, EDGE as i32);
        self.surface.commit();
    }
}

struct Events {
    shared: Arc<Shared>,
    look: Option<Look>,
}

impl Events {
    fn draw(&self) {
        self.shared.ready.store(true, Ordering::SeqCst);
        if let Some(look) = &self.look {
            look.draw(self.shared.acting.load(Ordering::SeqCst));
        }
    }
}

enum Window {
    Layer(ZwlrLayerSurfaceV1),
    Companion(XdgSurface, XdgToplevel),
}

/// The badge on the screen. Dropping it takes it away.
pub(crate) struct Badge {
    desktop: Connection,
    handle: QueueHandle<Events>,
    look: Look,
    window: Window,
    shared: Arc<Shared>,
}

fn image(color: u32) -> Vec<u8> {
    let edge = i64::from(EDGE);
    let border = (edge - i64::from(ring::EDGE)) / 2;
    let mut pixels = vec![BACK; (EDGE * EDGE) as usize];
    for span in ring::spans() {
        for x in span.x..span.x + i64::from(span.width) {
            let at = (span.y + border) * edge + x + border;
            pixels[at as usize] = color;
        }
    }
    pixels.into_iter().flat_map(u32::to_ne_bytes).collect()
}

fn memory(bytes: &[u8]) -> std::io::Result<File> {
    // SAFETY: the name is a C string, and the answer is checked before it is used.
    let fd = unsafe { libc::memfd_create(c"lattice-badge".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the kernel just made this descriptor, and nothing else owns it.
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(bytes)?;
    Ok(file)
}

fn failed<E: std::fmt::Display>(error: E) -> HarnessError {
    HarnessError::backend("wayland", format!("show the badge: {error}"), true)
}

impl Badge {
    /// Shows the badge. Without it the sharing goes on, because the desktop
    /// shows a mark of its own.
    pub(crate) fn open(overlay: Overlay) -> Option<Self> {
        Self::try_open(overlay).ok()
    }

    fn try_open(overlay: Overlay) -> HarnessResult<Self> {
        let desktop = Connection::connect_to_env().map_err(failed)?;
        let (globals, queue) = registry_queue_init::<Events>(&desktop).map_err(failed)?;
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).map_err(failed)?;
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).map_err(failed)?;
        let bytes = [image(RESTING), image(ACTING)].concat();
        let size = (EDGE * EDGE * 4) as i32;
        let file = memory(&bytes).map_err(failed)?;
        let pool = shm.create_pool(file.as_fd(), size * 2, &handle, ());
        let buffer = |index: i32| {
            let (edge, line) = (EDGE as i32, EDGE as i32 * 4);
            pool.create_buffer(
                size * index,
                edge,
                edge,
                line,
                Format::Argb8888,
                &handle,
                (),
            )
        };
        let surface = compositor.create_surface(&handle, ());
        let look = Look {
            surface: surface.clone(),
            resting: buffer(0),
            acting: buffer(1),
        };
        pool.destroy();
        let window = match overlay {
            Overlay::Layer => {
                let shell: ZwlrLayerShellV1 = globals.bind(&handle, 1..=4, ()).map_err(failed)?;
                let layer = shell.get_layer_surface(
                    &surface,
                    None,
                    Layer::Overlay,
                    NAME.into(),
                    &handle,
                    (),
                );
                layer.set_size(EDGE, EDGE);
                layer.set_anchor(Anchor::Top | Anchor::Right);
                layer.set_margin(MARGIN, MARGIN, MARGIN, MARGIN);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                let nothing = compositor.create_region(&handle, ());
                surface.set_input_region(Some(&nothing));
                nothing.destroy();
                Window::Layer(layer)
            }
            Overlay::Companion => {
                let shell: XdgWmBase = globals.bind(&handle, 1..=1, ()).map_err(failed)?;
                let window = shell.get_xdg_surface(&surface, &handle, ());
                let top = window.get_toplevel(&handle, ());
                top.set_title(TITLE.into());
                top.set_app_id(NAME.into());
                top.set_min_size(EDGE as i32, EDGE as i32);
                top.set_max_size(EDGE as i32, EDGE as i32);
                Window::Companion(window, top)
            }
        };
        surface.commit();
        let shared = Arc::new(Shared::default());
        let events = Events {
            shared: shared.clone(),
            look: Some(look.clone()),
        };
        thread::Builder::new()
            .name("lattice-badge".into())
            .spawn(move || listen(queue, events))
            .map_err(failed)?;
        desktop.flush().map_err(failed)?;
        Ok(Self {
            desktop,
            handle,
            look,
            window,
            shared,
        })
    }

    /// Calls `listener` when the person closes the badge.
    pub(crate) fn when_closed(&self, listener: impl Fn() + Send + Sync + 'static) {
        *self
            .shared
            .on_close
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
    }

    pub(crate) fn show(&self, acting: bool) {
        let before = self.shared.acting.swap(acting, Ordering::SeqCst);
        if before != acting && self.shared.ready.load(Ordering::SeqCst) {
            self.look.draw(acting);
            let _ = self.desktop.flush();
        }
    }
}

impl Drop for Badge {
    fn drop(&mut self) {
        self.shared.ended.store(true, Ordering::SeqCst);
        match &self.window {
            Window::Layer(layer) => layer.destroy(),
            Window::Companion(window, top) => {
                top.destroy();
                window.destroy();
            }
        }
        self.look.surface.destroy();
        self.desktop.display().sync(&self.handle, ());
        let _ = self.desktop.flush();
    }
}

fn listen(mut queue: EventQueue<Events>, mut events: Events) {
    while !events.shared.ended.load(Ordering::SeqCst) {
        if queue.blocking_dispatch(&mut events).is_err() {
            return;
        }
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

impl Dispatch<WlCallback, ()> for Events {
    fn event(
        _: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for Events {
    fn event(
        _: &mut Self,
        shell: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Events {
    fn event(
        events: &mut Self,
        window: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            window.ack_configure(serial);
            events.draw();
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Events {
    fn event(
        events: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            events.shared.close();
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for Events {
    fn event(
        events: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure { serial, .. } = event {
            layer.ack_configure(serial);
            events.draw();
        }
    }
}

delegate_noop!(Events: WlCompositor);
delegate_noop!(Events: WlRegion);
delegate_noop!(Events: WlShmPool);
delegate_noop!(Events: ZwlrLayerShellV1);
delegate_noop!(Events: ignore WlBuffer);
delegate_noop!(Events: ignore WlShm);
delegate_noop!(Events: ignore WlSurface);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_changes_its_ring_and_nothing_else() {
        let (resting, acting) = (image(RESTING), image(ACTING));
        assert_eq!(resting.len(), (EDGE * EDGE * 4) as usize);
        let pixels = |bytes: &[u8]| -> Vec<u32> {
            bytes
                .as_chunks()
                .0
                .iter()
                .map(|pixel| u32::from_ne_bytes(*pixel))
                .collect()
        };
        for (before, after) in pixels(&resting).into_iter().zip(pixels(&acting)) {
            assert!(matches!((before, after), (BACK, BACK) | (RESTING, ACTING)));
        }
        assert!(pixels(&acting).contains(&ACTING));
    }
}
