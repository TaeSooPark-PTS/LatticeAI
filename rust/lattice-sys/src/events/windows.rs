use std::ffi::c_void;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Memory::{
    CreateMemoryResourceNotification, HighMemoryResourceNotification, LowMemoryResourceNotification,
};
use windows_sys::Win32::System::Power::{
    PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK;

use super::SystemChange;

const POWER_SOURCE: GUID = GUID::from_u128(0x5d3e9a59_e9d5_4b00_a6bd_ff34ff516548);
const POWER_SAVING: GUID = GUID::from_u128(0xe00958c0_c213_4ace_ac77_fecced2eeea5);

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was created by this module and is closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

struct Registration(HPOWERNOTIFY);

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: the registration was returned by a successful call and ends exactly once.
        unsafe { PowerSettingUnregisterNotification(self.0) };
    }
}

/// Fields drop in order, so the registrations end before the event they signal closes.
pub(super) struct Source {
    registrations: Vec<Registration>,
    changed: Handle,
    low: Handle,
    high: Handle,
    short_of_memory: bool,
}

impl Source {
    pub(super) fn open() -> Option<Self> {
        // SAFETY: null attributes and name ask for an unnamed auto-reset event that starts unset.
        let changed = owned(unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) })?;
        // SAFETY: the call takes one constant and returns a new handle or null.
        let low =
            owned(unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) })?;
        // SAFETY: the call takes one constant and returns a new handle or null.
        let high =
            owned(unsafe { CreateMemoryResourceNotification(HighMemoryResourceNotification) })?;
        let registrations = [POWER_SOURCE, POWER_SAVING]
            .iter()
            .filter_map(|setting| subscribe(setting, changed.0))
            .collect();
        Some(Self {
            registrations,
            changed,
            low,
            high,
            short_of_memory: false,
        })
    }

    /// The memory objects stay set while their condition holds, so each is waited on in turn.
    pub(super) fn wait(&mut self) -> Option<SystemChange> {
        let memory = if self.short_of_memory {
            &self.high
        } else {
            &self.low
        };
        let handles = [self.changed.0, memory.0];
        // SAFETY: `handles` holds two live handles owned by `self` and the count says so.
        let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        if woke == WAIT_OBJECT_0 {
            return Some(SystemChange {
                power: !self.registrations.is_empty(),
                memory: false,
            });
        }
        if woke == WAIT_OBJECT_0 + 1 {
            self.short_of_memory = !self.short_of_memory;
            return Some(SystemChange {
                power: false,
                memory: true,
            });
        }
        None
    }
}

fn owned(handle: HANDLE) -> Option<Handle> {
    (!handle.is_null()).then(|| Handle(handle))
}

unsafe extern "system" fn setting_changed(
    context: *const c_void,
    _kind: u32,
    _setting: *const c_void,
) -> u32 {
    // SAFETY: the context is the event handle given at registration, which outlives the registration.
    unsafe { SetEvent(context.cast_mut()) };
    ERROR_SUCCESS
}

fn subscribe(setting: &GUID, event: HANDLE) -> Option<Registration> {
    let mut recipient = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(setting_changed),
        Context: event,
    };
    let mut registration = std::ptr::null_mut();
    // SAFETY: with DEVICE_NOTIFY_CALLBACK the recipient is a pointer to subscribe parameters, which the call copies; the out-pointer names a live variable.
    let status = unsafe {
        PowerSettingRegisterNotification(
            setting,
            DEVICE_NOTIFY_CALLBACK,
            std::ptr::from_mut(&mut recipient).cast(),
            &mut registration,
        )
    };
    (status == ERROR_SUCCESS).then_some(Registration(registration as HPOWERNOTIFY))
}
