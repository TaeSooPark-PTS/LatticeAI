//! The scales of the monitors.

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};

/// No desktop offers more.
const MOST: u32 = 4;

struct Largest(u32);

impl Dispatch<WlRegistry, GlobalListContents> for Largest {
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

impl Dispatch<WlOutput, ()> for Largest {
    fn event(
        found: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Scale { factor } = event {
            found.0 = found.0.max(u32::try_from(factor).unwrap_or(1)).min(MOST);
        }
    }
}

fn ask() -> Option<u32> {
    let desktop = Connection::connect_to_env().ok()?;
    let (list, mut queue) = registry_queue_init::<Largest>(&desktop).ok()?;
    let handle = queue.handle();
    let mut outputs = 0;
    list.contents().with_list(|all| {
        for global in all.iter().filter(|own| own.interface == "wl_output") {
            let version = global.version.min(2);
            let _: WlOutput = list.registry().bind(global.name, version, &handle, ());
            outputs += 1;
        }
    });
    let mut found = Largest(1);
    queue.roundtrip(&mut found).ok()?;
    (outputs > 0).then_some(found.0)
}

/// The largest scale of all monitors. A fractional one is rounded up, as the
/// desktop itself does it. Without an answer every scale is possible.
pub(super) fn largest_scale() -> u32 {
    ask().unwrap_or(MOST)
}
