//! One connection to the X server.

use std::sync::OnceLock;

use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{Atom, ConnectionExt, ImageOrder, Window};
use x11rb::protocol::{composite, damage, res, shape, shm, xfixes, xinput, xkb, xtest};
use x11rb::rust_connection::RustConnection;

pub(crate) const NEEDED: [&str; 6] = [
    res::X11_EXTENSION_NAME,
    shape::X11_EXTENSION_NAME,
    xfixes::X11_EXTENSION_NAME,
    xinput::X11_EXTENSION_NAME,
    xkb::X11_EXTENSION_NAME,
    xtest::X11_EXTENSION_NAME,
];
const XWAYLAND: &str = "XWAYLAND";

/// Turns an error of the X server into one that says what was attempted.
pub(crate) fn failed<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> HarnessError + '_ {
    move |error| HarnessError::backend("x11", format!("{what}: {error}"), true)
}

x11rb::atom_manager! {
    /// Names that this module looks up once.
    pub(crate) Atoms:
    AtomsCookie {
        WM_STATE,
        WM_PROTOCOLS,
        UTF8_STRING,
        XdndSelection,
        _GTK_FRAME_EXTENTS,
        _NET_WM_NAME,
        _NET_WM_PING,
        XTEST_DEVICE: b"XTEST Device",
    }
}

/// Whether the session is known to be of another kind. Programs on Wayland
/// also reach an X server, which shows them only a part of the desktop.
pub fn is_wayland(session: Option<&str>, wayland_display: Option<&str>) -> bool {
    match session {
        Some("x11") => false,
        Some("wayland") => true,
        _ => wayland_display.is_some_and(|name| !name.is_empty()),
    }
}

pub(crate) struct Server {
    pub(crate) x: RustConnection,
    pub(crate) root: Window,
    pub(crate) screen: usize,
    pub(crate) atoms: Atoms,
}

impl Server {
    pub(crate) fn connect() -> HarnessResult<Self> {
        let session = std::env::var("XDG_SESSION_TYPE").ok();
        let wayland = std::env::var("WAYLAND_DISPLAY").ok();
        if is_wayland(session.as_deref(), wayland.as_deref()) {
            return Err(HarnessError::unsupported(
                "X11 control in a Wayland session",
            ));
        }
        let (x, screen) = RustConnection::connect(None).map_err(failed("connect"))?;
        if has(&x, XWAYLAND)? {
            return Err(HarnessError::unsupported(
                "X11 control in a Wayland session",
            ));
        }
        for name in NEEDED {
            if !has(&x, name)? {
                return Err(HarnessError::unsupported(format!(
                    "an X server without {name}"
                )));
            }
        }
        negotiate(&x)?;
        let atoms = Atoms::new(&x)
            .map_err(failed("look up names"))?
            .reply()
            .map_err(failed("look up names"))?;
        let root = x.setup().roots[screen].root;
        Ok(Self {
            x,
            root,
            screen,
            atoms,
        })
    }

    pub(crate) fn has(&self, extension: &'static str) -> bool {
        has(&self.x, extension).unwrap_or(false)
    }

    /// Whether pictures arrive as 32-bit pixels with the blue byte first.
    pub(crate) fn is_plain(&self, depth: u8, visual: u32) -> bool {
        let setup = self.x.setup();
        let wide = setup
            .pixmap_formats
            .iter()
            .any(|format| format.depth == depth && format.bits_per_pixel == 32);
        let colors = setup.roots[self.screen]
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .find(|known| known.visual_id == visual)
            .is_some_and(|known| {
                (known.red_mask, known.green_mask, known.blue_mask) == (0xff_0000, 0xff00, 0xff)
            });
        wide && colors && setup.image_byte_order == ImageOrder::LSB_FIRST
    }

    pub(crate) fn atom(&self, name: &str) -> HarnessResult<Atom> {
        self.x
            .intern_atom(false, name.as_bytes())
            .map_err(failed("look up a name"))?
            .reply()
            .map(|reply| reply.atom)
            .map_err(failed("look up a name"))
    }

    /// Waits until the server has done everything asked so far.
    pub(crate) fn settle(&self) -> HarnessResult<()> {
        self.x
            .get_input_focus()
            .map_err(failed("wait for the server"))?
            .reply()
            .map(|_| ())
            .map_err(failed("wait for the server"))
    }
}

fn has(x: &RustConnection, extension: &'static str) -> HarnessResult<bool> {
    x.extension_information(extension)
        .map(|found| found.is_some())
        .map_err(failed("list extensions"))
}

/// Tells the server which version of each extension is spoken here. Requests
/// before that are errors.
fn negotiate(x: &RustConnection) -> HarnessResult<()> {
    let refused = failed("agree on extensions");
    macro_rules! agree {
        ($($asked:expr),+ $(,)?) => {
            $($asked.map_err(failed("agree on extensions"))?.reply().map_err(&refused)?;)+
        };
    }
    agree!(
        xinput::xi_query_version(x, 2, 3),
        xkb::use_extension(x, 1, 0),
        xfixes::query_version(x, 5, 0),
        res::query_version(x, 1, 2),
    );
    if has(x, composite::X11_EXTENSION_NAME)? {
        agree!(composite::query_version(x, 0, 4));
    }
    if has(x, damage::X11_EXTENSION_NAME)? {
        agree!(damage::query_version(x, 1, 1));
    }
    if has(x, shm::X11_EXTENSION_NAME)? {
        agree!(shm::query_version(x));
    }
    Ok(())
}

/// A connection for questions that any thread may ask.
pub(crate) fn shared() -> HarnessResult<&'static Server> {
    static SHARED: OnceLock<Server> = OnceLock::new();
    if let Some(server) = SHARED.get() {
        return Ok(server);
    }
    let server = Server::connect()?;
    Ok(SHARED.get_or_init(|| server))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wayland_session_is_never_taken_for_an_x11_one() {
        assert!(is_wayland(Some("wayland"), None));
        assert!(is_wayland(Some("tty"), Some("wayland-0")));
        assert!(is_wayland(None, Some("wayland-0")));
        assert!(!is_wayland(None, None));
        assert!(!is_wayland(None, Some("")));
        assert!(!is_wayland(Some("x11"), Some("wayland-0")));
    }
}
