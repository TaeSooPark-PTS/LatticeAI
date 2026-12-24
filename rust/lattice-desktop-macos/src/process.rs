//! Who a process is, and whether it hosts a terminal.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, PoisonError};

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::dictionary::CFDictionaryRef;
use lattice_control_core::sink::{classify_host, HostClass, ProcessTty};
use lattice_control_core::target::ProcessIdentity;
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::{desktop, ffi};

const REMOTE_SCREENS: [&str; 9] = [
    "com.apple.screensharing",
    "com.microsoft.rdc",
    "com.teamviewer",
    "com.philandro.anydesk",
    "com.realvnc",
    "com.parallels",
    "com.vmware",
    "com.utmapp",
    "com.citrix",
];

fn owned(raw: *const c_void) -> Option<CFType> {
    (!raw.is_null())
        // SAFETY: `raw` is non-null and every caller passes an object it received at +1 from a Copy function.
        .then(|| unsafe { CFType::wrap_under_create_rule(raw) })
}

/// The code directory hash of a running process, if its signature is intact.
fn code_hash(pid: i32) -> Option<String> {
    let wanted = CFDictionary::from_CFType_pairs(&[(
        CFString::from_static_string("pid"),
        CFNumber::from(pid),
    )]);
    let mut code: *mut c_void = ptr::null_mut();
    // SAFETY: `wanted` is a live dictionary, a null host means the kernel's root of trust, and `code` is a writable out-pointer.
    let found = unsafe {
        ffi::SecCodeCopyGuestWithAttributes(
            ptr::null_mut(),
            wanted.as_concrete_TypeRef(),
            0,
            &mut code,
        )
    };
    let code = owned(code).filter(|_| found == 0)?;
    // SAFETY: `code` is a live SecCode, no flags are set and no requirement is given.
    if unsafe { ffi::SecCodeCheckValidity(code.as_CFTypeRef().cast_mut(), 0, ptr::null_mut()) } != 0
    {
        return None;
    }
    let mut information: CFDictionaryRef = ptr::null();
    // SAFETY: `code` is a live SecCode, which this call accepts in place of a static one, and `information` is a writable out-pointer.
    let read = unsafe {
        ffi::SecCodeCopySigningInformation(code.as_CFTypeRef().cast_mut(), 0, &mut information)
    };
    if read != 0 || information.is_null() {
        return None;
    }
    // SAFETY: the call succeeded with a non-null dictionary owned at +1, so the create rule takes that reference.
    let information: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(information) };
    let hash = information
        .find(CFString::from_static_string("unique"))?
        .downcast::<CFData>()?;
    Some(
        hash.bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// Identities that were already looked up.
#[derive(Default)]
pub struct Processes {
    signatures: Mutex<HashMap<(u32, u64), String>>,
}

impl Processes {
    pub fn identity(&self, pid: i32) -> HarnessResult<ProcessIdentity> {
        let gone = || HarnessError::not_found("the process of the window in front");
        let id = u32::try_from(pid).map_err(|_| gone())?;
        let started = lattice_sys::clock::process_started(id).ok_or_else(gone)?;
        let mut known = self
            .signatures
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let signature = known.entry((id, started)).or_insert_with(|| {
            code_hash(pid).unwrap_or_else(|| {
                let path = desktop::bundle_path_for_pid(pid).unwrap_or_default();
                format!("unsigned:{path}")
            })
        });
        Ok(ProcessIdentity {
            pid: id,
            started,
            signature: signature.clone(),
        })
    }
}

fn info<T>(pid: i32, flavor: i32) -> Option<T> {
    let mut out = std::mem::MaybeUninit::<T>::zeroed();
    let size = size_of::<T>() as i32;
    // SAFETY: `out` has room for `size` bytes, and callers pair `T` with the flavor that writes it.
    let written = unsafe { libc::proc_pidinfo(pid, flavor, 0, out.as_mut_ptr().cast(), size) };
    // SAFETY: the kernel filled the whole value, which holds only integers and started zeroed.
    (written == size).then(|| unsafe { out.assume_init() })
}

/// Every process with its parent and, where it may be read, its terminal.
fn table() -> Vec<ProcessTty> {
    // SAFETY: a null buffer of no length only asks for the number of processes.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) }.max(0) as usize;
    let mut pids = vec![0i32; count + 64];
    let size = (pids.len() * size_of::<i32>()) as i32;
    // SAFETY: `pids` owns exactly `size` writable bytes.
    let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(filled.max(0) as usize);
    pids.into_iter()
        .filter_map(|pid| {
            let short: libc::proc_bsdshortinfo = info(pid, libc::PROC_PIDT_SHORTBSDINFO)?;
            let full: Option<libc::proc_bsdinfo> = info(pid, libc::PROC_PIDTBSDINFO);
            Some(ProcessTty {
                pid: short.pbsi_pid,
                parent: short.pbsi_ppid,
                tty: full
                    .map(|full| full.e_tdev)
                    .filter(|device| !matches!(*device, 0 | u32::MAX))
                    .map(u64::from),
            })
        })
        .collect()
}

pub fn host_class(process: &ProcessIdentity) -> HostClass {
    let Ok(pid) = i32::try_from(process.pid) else {
        return HostClass::Unknown;
    };
    let app = desktop::app_identity(pid).bundle_id.to_ascii_lowercase();
    if REMOTE_SCREENS.iter().any(|known| app.starts_with(known)) {
        return HostClass::OpaqueRemote;
    }
    classify_host(process.pid, &table())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_has_a_stable_identity_and_a_known_parent() {
        let own = std::process::id();
        let processes = Processes::default();
        let first = processes.identity(own as i32).expect("identity");
        assert_eq!(first, processes.identity(own as i32).expect("identity"));
        assert!(table().iter().any(|row| row.pid == own && row.parent > 0));
        assert_ne!(host_class(&first), HostClass::Unknown);
    }
}
