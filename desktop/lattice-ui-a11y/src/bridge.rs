//! Hands the tree to the accessibility interface of the system.
//!
//! The adapters belong to the thread of the window, which is also the one where iced updates the
//! application, so they wait in a variable of that thread.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};

use accesskit::{
    Action, ActionHandler, ActionRequest, ActivationHandler, NodeId, TreeId, TreeUpdate,
};
use iced::futures::channel::mpsc::Sender;
use iced::window::raw_window_handle::RawWindowHandle;
use iced::window::Window;

#[cfg_attr(target_os = "macos", path = "bridge/macos.rs")]
#[cfg_attr(windows, path = "bridge/windows.rs")]
#[cfg_attr(target_os = "linux", path = "bridge/linux.rs")]
mod platform;

thread_local! {
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}

/// A wish of the person who uses a screen reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Press(NodeId),
    Focus(NodeId),
}

struct Bridge {
    adapter: platform::Adapter,
    latest: Latest,
}

#[derive(Clone)]
struct Latest(Arc<Mutex<Option<TreeUpdate>>>);

impl ActivationHandler for Latest {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Wishes(Sender<Ask>);

impl ActionHandler for Wishes {
    fn do_action(&mut self, request: ActionRequest) {
        if request.target_tree != TreeId::ROOT {
            return;
        }
        let ask = match request.action {
            Action::Click => Ask::Press(request.target_node),
            Action::Focus => Ask::Focus(request.target_node),
            _ => return,
        };
        let _ = self.0.try_send(ask);
    }
}

/// Connects a window that was never visible. Returns whether the system has such an interface.
pub fn attach(window: &dyn Window, sender: Sender<Ask>) -> bool {
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let latest = Latest(Arc::new(Mutex::new(None)));
    let adapter = platform::connect(handle.as_raw(), latest.clone(), Wishes(sender));
    let connected = adapter.is_some();
    BRIDGE.with_borrow_mut(|bridge| {
        *bridge = adapter.map(|adapter| Bridge { adapter, latest });
    });
    connected
}

/// Must come before the window closes, because the adapter holds on to it.
pub fn detach() {
    drop(BRIDGE.take());
}

pub fn show(update: TreeUpdate) {
    let raise = BRIDGE.with_borrow_mut(|bridge| {
        let bridge = bridge.as_mut()?;
        *bridge
            .latest
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(update.clone());
        platform::show(&mut bridge.adapter, update)
    });
    if let Some(raise) = raise {
        raise();
    }
}

pub fn focused(focused: bool) {
    let raise = BRIDGE.with_borrow_mut(|bridge| {
        bridge
            .as_mut()
            .and_then(|bridge| platform::focused(&mut bridge.adapter, focused))
    });
    if let Some(raise) = raise {
        raise();
    }
}

/// Tells the system what changed, once nothing here is borrowed any more.
type Raise = Box<dyn FnOnce()>;
