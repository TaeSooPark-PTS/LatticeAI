use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::HarnessResult;

/// Keeps the kill-switch shortcut registered until it is dropped.
#[derive(Debug)]
pub struct HotkeyGuard {
    #[cfg(target_os = "macos")]
    _tap: lattice_desktop_macos::hotkey::HotkeyGuard,
}

/// Listens for the default shortcut and engages `switch` when the person presses it.
#[cfg(target_os = "macos")]
pub fn register_kill_hotkey(switch: &AtomicKillSwitch) -> HarnessResult<HotkeyGuard> {
    let chord = AtomicKillSwitch::default_chord()?;
    lattice_desktop_macos::hotkey::register_hotkey(switch.clone(), chord)
        .map(|_tap| HotkeyGuard { _tap })
}

/// Listens for the default shortcut and engages `switch` when the person presses it.
#[cfg(not(target_os = "macos"))]
pub fn register_kill_hotkey(_switch: &AtomicKillSwitch) -> HarnessResult<HotkeyGuard> {
    Err(lattice_harness_api::HarnessError::unsupported(
        "the kill-switch hotkey requires macOS",
    ))
}
