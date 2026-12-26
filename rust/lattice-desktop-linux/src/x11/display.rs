//! The monitors of the screen.

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::computer::DisplayInfo;
use lattice_harness_api::HarnessResult;
use x11rb::protocol::randr;
use x11rb::protocol::xproto::ConnectionExt;

use super::server::{failed, Server};
use crate::geometry;

pub(crate) fn screen(server: &Server) -> HarnessResult<PixelRect> {
    let size = server
        .x
        .get_geometry(server.root)
        .map_err(failed("measure the screen"))?
        .reply()
        .map_err(failed("measure the screen"))?;
    Ok(PixelRect {
        x: 0,
        y: 0,
        width: u32::from(size.width),
        height: u32::from(size.height),
    })
}

/// The monitors, the main one first. Two that show the same are one.
pub(crate) fn displays(server: &Server) -> HarnessResult<Vec<DisplayInfo>> {
    let mut monitors = if server.has(randr::X11_EXTENSION_NAME) {
        randr::get_monitors(&server.x, server.root, true)
            .map_err(failed("list monitors"))?
            .reply()
            .map(|reply| reply.monitors)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    monitors.sort_by_key(|monitor| !monitor.primary);
    let mut found: Vec<DisplayInfo> = Vec::new();
    for monitor in monitors {
        let bounds = PixelRect {
            x: i64::from(monitor.x),
            y: i64::from(monitor.y),
            width: u32::from(monitor.width),
            height: u32::from(monitor.height),
        };
        let shown = geometry::display(monitor.name, bounds);
        if bounds.width > 0
            && bounds.height > 0
            && !found.iter().any(|known| known.logical == shown.logical)
        {
            found.push(shown);
        }
    }
    if found.is_empty() {
        found.push(geometry::display(1, screen(server)?));
    }
    Ok(found)
}
