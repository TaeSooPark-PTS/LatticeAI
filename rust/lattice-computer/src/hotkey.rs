use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::HarnessResult;

#[cfg(target_os = "linux")]
use lattice_desktop_linux::stop as watch;
#[cfg(target_os = "macos")]
use lattice_desktop_macos::tap as watch;
#[cfg(windows)]
use lattice_desktop_windows::watch;

#[cfg(target_os = "macos")]
type Listening = watch::TapGuard;
#[cfg(target_os = "linux")]
type Listening = watch::StopGuard;
#[cfg(windows)]
type Listening = watch::WatchGuard;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
type Listening = ();

/// Keeps the kill-switch shortcut registered until it is dropped.
#[derive(Debug)]
pub struct HotkeyGuard {
    _listening: Listening,
}

/// Listens for the default shortcut and engages `switch` when the person presses it.
///
/// A Wayland session lets no program listen to the keyboard. There the desktop
/// asks for the shortcut together with the window that the person shares, and
/// the person can also run `ltcai stop` or end the sharing.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub fn register_kill_hotkey(switch: &AtomicKillSwitch) -> HarnessResult<HotkeyGuard> {
    let chord = AtomicKillSwitch::default_chord()?;
    watch::register_hotkey(switch.clone(), chord).map(|_listening| HotkeyGuard { _listening })
}

/// Listens for the default shortcut and engages `switch` when the person presses it.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn register_kill_hotkey(_switch: &AtomicKillSwitch) -> HarnessResult<HotkeyGuard> {
    Err(lattice_harness_api::HarnessError::unsupported(
        "the kill-switch hotkey on this platform",
    ))
}
