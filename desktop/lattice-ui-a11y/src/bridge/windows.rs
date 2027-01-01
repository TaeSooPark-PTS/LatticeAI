use accesskit::TreeUpdate;
pub(super) use accesskit_windows::SubclassingAdapter as Adapter;
use accesskit_windows::HWND;

use super::{Latest, Raise, RawWindowHandle, Wishes};

pub(super) fn connect(window: RawWindowHandle, latest: Latest, wishes: Wishes) -> Option<Adapter> {
    let RawWindowHandle::Win32(window) = window else {
        return None;
    };
    let window = HWND(window.hwnd.get() as *mut std::ffi::c_void);
    Some(Adapter::new(window, latest, wishes))
}

pub(super) fn show(adapter: &mut Adapter, update: TreeUpdate) -> Option<Raise> {
    let events = adapter.update_if_active(|| update)?;
    Some(Box::new(|| events.raise()))
}

/// The adapter reads the focus from the messages of the window.
pub(super) fn focused(_: &mut Adapter, _: bool) -> Option<Raise> {
    None
}
