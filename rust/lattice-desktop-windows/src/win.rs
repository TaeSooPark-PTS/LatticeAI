//! Small pieces every part of the Windows side needs.

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};

/// A kernel handle that is closed when it goes away.
pub(crate) struct Owned(pub(crate) HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: The handle came from a call that hands over ownership, and nothing else closes it.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Turns an error of Windows into one of the harness.
pub(crate) fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> HarnessError {
    move |error| HarnessError::backend("windows", format!("{what}: {error}"), true)
}

pub(crate) fn pixels(rect: RECT) -> PixelRect {
    PixelRect {
        x: i64::from(rect.left),
        y: i64::from(rect.top),
        width: rect.right.saturating_sub(rect.left).max(0) as u32,
        height: rect.bottom.saturating_sub(rect.top).max(0) as u32,
    }
}

pub(crate) fn number(window: HWND) -> u64 {
    window.0 as usize as u64
}

pub(crate) fn handle(window: u64) -> HWND {
    HWND(window as usize as *mut _)
}

/// Text up to the first zero.
pub(crate) fn text(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Reads a text whose call reports how long it is, growing the buffer once.
pub(crate) fn sized_text(
    mut call: impl FnMut(PWSTR, &mut u32) -> HarnessResult<()>,
) -> HarnessResult<String> {
    let mut buffer = vec![0u16; 1024];
    let mut length = buffer.len() as u32;
    if call(PWSTR(buffer.as_mut_ptr()), &mut length).is_err() {
        buffer = vec![0u16; 32_768];
        length = buffer.len() as u32;
        call(PWSTR(buffer.as_mut_ptr()), &mut length)?;
    }
    Ok(text(&buffer))
}

/// A random number that is never zero and never negative.
///
/// It has 31 bits, because Windows hands on only the lower half of what a mouse event carries.
pub(crate) fn random_nonce() -> HarnessResult<i64> {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let mut bytes = [0u8; 4];
    // SAFETY: Without an algorithm handle the system generator fills the given buffer.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(HarnessError::internal(format!(
            "random marker: {:#x}",
            status.0
        )));
    }
    Ok(i64::from(u32::from_ne_bytes(bytes) >> 1 | 1))
}
