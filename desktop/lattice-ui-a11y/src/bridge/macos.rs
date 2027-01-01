use accesskit::TreeUpdate;
pub(super) use accesskit_macos::SubclassingAdapter as Adapter;

use super::{Latest, Raise, RawWindowHandle, Wishes};

#[allow(unsafe_code)]
pub(super) fn connect(window: RawWindowHandle, latest: Latest, wishes: Wishes) -> Option<Adapter> {
    let RawWindowHandle::AppKit(window) = window else {
        return None;
    };
    // SAFETY: the handle is borrowed from a window, so the view lives until the adapter retains it.
    Some(unsafe { Adapter::new(window.ns_view.as_ptr(), latest, wishes) })
}

pub(super) fn show(adapter: &mut Adapter, update: TreeUpdate) -> Option<Raise> {
    let events = adapter.update_if_active(|| update)?;
    Some(Box::new(|| events.raise()))
}

pub(super) fn focused(adapter: &mut Adapter, focused: bool) -> Option<Raise> {
    let events = adapter.update_view_focus_state(focused)?;
    Some(Box::new(|| events.raise()))
}
