use accesskit::{DeactivationHandler, TreeUpdate};
pub(super) use accesskit_unix::Adapter;

use super::{Latest, Raise, RawWindowHandle, Wishes};

struct Nothing;

impl DeactivationHandler for Nothing {
    fn deactivate_accessibility(&mut self) {}
}

pub(super) fn connect(_: RawWindowHandle, latest: Latest, wishes: Wishes) -> Option<Adapter> {
    Some(Adapter::new(latest, wishes, Nothing))
}

pub(super) fn show(adapter: &mut Adapter, update: TreeUpdate) -> Option<Raise> {
    adapter.update_if_active(|| update);
    None
}

pub(super) fn focused(adapter: &mut Adapter, focused: bool) -> Option<Raise> {
    adapter.update_window_focus_state(focused);
    None
}
