//! Cutting this process off from the network with Seatbelt.

use std::ffi::CStr;
use std::ptr;

use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ffi;

const PROFILE: &CStr = c"(version 1)(allow default)(deny network*)";

/// Denies every kind of network use to this process and its children, for as
/// long as they run.
pub fn deny_network() -> HarnessResult<()> {
    let mut reason = ptr::null_mut();
    // SAFETY: `PROFILE` is a NUL-terminated profile source, zero selects source text, and `reason` is a writable out-pointer.
    let status = unsafe { ffi::sandbox_init(PROFILE.as_ptr(), 0, &mut reason) };
    if status == 0 {
        return Ok(());
    }
    let detail = if reason.is_null() {
        format!("status {status}")
    } else {
        // SAFETY: `reason` is a non-null NUL-terminated string that sandbox_init allocated; it is copied before it is freed once.
        unsafe {
            let detail = CStr::from_ptr(reason).to_string_lossy().into_owned();
            ffi::sandbox_free_error(reason);
            detail
        }
    };
    Err(HarnessError::unsupported(format!(
        "network isolation: {detail}"
    )))
}
