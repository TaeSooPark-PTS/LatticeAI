use std::os::windows::ffi::OsStrExt;
use std::sync::{Arc, Mutex};

use lattice_harness_api::{HarnessError, HarnessResult};
use windows_sys::Win32::Foundation::{LocalFree, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
    ACCESS_MODE, EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS,
    SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile,
    DeriveAppContainerSidFromAppContainerName, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, FreeSid, WinCapabilityInternetClientSid,
    WinCapabilityPrivateNetworkClientServerSid, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;

use crate::windows_job::RootGrant;

pub(crate) fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// # Safety
///
/// `text` must point to a NUL-terminated UTF-16 string that stays valid for the whole call.
unsafe fn owned_wide_string(text: *const u16) -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    let mut len = 0usize;
    // SAFETY: The caller guarantees `text` is NUL-terminated, so every index up to and including the terminator is in bounds.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: The loop above found the terminator at `len`, so the first `len` units are initialised and in bounds.
    std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(text, len) })
}

pub(crate) struct AppContainer {
    name: Vec<u16>,
    sid: PSID,
    capability_sids: Vec<Vec<u8>>,
    capabilities: Vec<SID_AND_ATTRIBUTES>,
}

impl AppContainer {
    pub(crate) fn create(name: &str, network_denied: bool) -> HarnessResult<Self> {
        let wide_name = wide(std::ffi::OsStr::new(name));
        let mut capability_sids = Vec::new();
        if !network_denied {
            for kind in [
                WinCapabilityInternetClientSid,
                WinCapabilityPrivateNetworkClientServerSid,
            ] {
                capability_sids.push(well_known_sid(kind)?);
            }
        }
        let mut sid: PSID = std::ptr::null_mut();
        // SAFETY: `wide_name` is a live NUL-terminated UTF-16 string, no capabilities are passed (null, 0), and `sid` is a writable out-pointer.
        let created = unsafe {
            CreateAppContainerProfile(
                wide_name.as_ptr(),
                wide_name.as_ptr(),
                wide_name.as_ptr(),
                std::ptr::null(),
                0,
                &mut sid,
            )
        };
        let already_exists = (0x8007_0000u32 | ERROR_ALREADY_EXISTS) as i32;
        if created == already_exists {
            // SAFETY: `wide_name` is a live NUL-terminated UTF-16 string and `sid` is a writable out-pointer.
            let derived =
                unsafe { DeriveAppContainerSidFromAppContainerName(wide_name.as_ptr(), &mut sid) };
            if derived < 0 || sid.is_null() {
                return Err(HarnessError::internal(format!(
                    "DeriveAppContainerSidFromAppContainerName failed for {name}: {derived:#x}"
                )));
            }
        } else if created < 0 || sid.is_null() {
            return Err(HarnessError::internal(format!(
                "CreateAppContainerProfile failed for {name}: {created:#x}"
            )));
        }
        let mut container = Self {
            name: wide_name,
            sid,
            capability_sids,
            capabilities: Vec::new(),
        };
        container.capabilities = container
            .capability_sids
            .iter_mut()
            .map(|buffer| SID_AND_ATTRIBUTES {
                Sid: buffer.as_mut_ptr().cast(),
                Attributes: SE_GROUP_ENABLED as u32,
            })
            .collect();
        Ok(container)
    }

    pub(crate) fn sid(&self) -> PSID {
        self.sid
    }

    pub(crate) fn folder(&self) -> HarnessResult<std::path::PathBuf> {
        let mut sid_text: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: `self.sid` is the live AppContainer SID this value owns and `sid_text` is a writable out-pointer.
        if unsafe { ConvertSidToStringSidW(self.sid, &mut sid_text) } == 0 || sid_text.is_null() {
            return Err(HarnessError::internal(format!(
                "ConvertSidToStringSidW failed for the AppContainer SID: {}",
                std::io::Error::last_os_error()
            )));
        }
        let mut folder: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: `sid_text` is a live NUL-terminated string from ConvertSidToStringSidW and `folder` is a writable out-pointer.
        let status = unsafe { GetAppContainerFolderPath(sid_text, &mut folder) };
        // SAFETY: `sid_text` was allocated by ConvertSidToStringSidW with LocalAlloc and is freed exactly once after its last use.
        unsafe { LocalFree(sid_text.cast()) };
        if status < 0 || folder.is_null() {
            return Err(HarnessError::internal(format!(
                "GetAppContainerFolderPath failed: {status:#x}"
            )));
        }
        // SAFETY: `folder` is a non-null NUL-terminated string returned by GetAppContainerFolderPath.
        let path = unsafe { owned_wide_string(folder) };
        // SAFETY: `folder` was allocated with CoTaskMemAlloc by GetAppContainerFolderPath, was copied above, and is freed exactly once.
        unsafe { CoTaskMemFree(folder.cast()) };
        Ok(std::path::PathBuf::from(path))
    }

    pub(crate) fn capabilities(&mut self) -> (*mut SID_AND_ATTRIBUTES, u32) {
        if self.capabilities.is_empty() {
            return (std::ptr::null_mut(), 0);
        }
        (
            self.capabilities.as_mut_ptr(),
            self.capabilities.len() as u32,
        )
    }

    #[cfg(test)]
    pub(crate) fn capability_count(&self) -> usize {
        self.capabilities.len()
    }
}

impl Drop for AppContainer {
    fn drop(&mut self) {
        // SAFETY: `self.sid` is freed only when non-null and only here, and `self.name` is a live NUL-terminated UTF-16 profile name.
        unsafe {
            if !self.sid.is_null() {
                FreeSid(self.sid);
            }
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

fn well_known_sid(kind: i32) -> HarnessResult<Vec<u8>> {
    let mut buffer = vec![0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut size = SECURITY_MAX_SID_SIZE;
    // SAFETY: `buffer` holds SECURITY_MAX_SID_SIZE writable bytes and `size` carries that capacity in; a null domain SID is allowed for these kinds.
    let ok = unsafe {
        CreateWellKnownSid(
            kind,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if ok == 0 {
        return Err(HarnessError::internal(format!(
            "CreateWellKnownSid({kind}) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    buffer.truncate(size as usize);
    Ok(buffer)
}

pub(crate) fn access_mask(write: bool) -> u32 {
    if write {
        FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | FILE_GENERIC_WRITE | DELETE
    } else {
        FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
    }
}

fn edit_dacl(path: &[u16], sid: PSID, mode: ACCESS_MODE, access: u32) -> HarnessResult<()> {
    let mut old_dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `path` is a live NUL-terminated UTF-16 path; only the DACL and descriptor out-pointers are requested and both are writable locals.
    let read = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut old_dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if read != 0 {
        return Err(HarnessError::internal(format!(
            "GetNamedSecurityInfoW failed: {}",
            std::io::Error::from_raw_os_error(read as i32)
        )));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: mode,
        grfInheritance: if mode == GRANT_ACCESS {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.cast(),
        },
    };
    let mut new_dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `entry` is a fully initialised EXPLICIT_ACCESS_W, `old_dacl` points into the still-live descriptor, and `new_dacl` is a writable out-pointer.
    let merged = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    // SAFETY: `descriptor` was allocated by GetNamedSecurityInfoW and is no longer needed once SetEntriesInAclW has copied the merged ACL; it is freed exactly once.
    unsafe {
        LocalFree(descriptor);
    }
    if merged != 0 {
        return Err(HarnessError::internal(format!(
            "SetEntriesInAclW failed: {}",
            std::io::Error::from_raw_os_error(merged as i32)
        )));
    }
    // SAFETY: `path` is a live NUL-terminated UTF-16 path and `new_dacl` is the ACL just built by SetEntriesInAclW.
    let written = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_dacl,
            std::ptr::null(),
        )
    };
    // SAFETY: `new_dacl` was allocated by SetEntriesInAclW and is freed exactly once after its last use.
    unsafe {
        LocalFree(new_dacl.cast());
    }
    if written != 0 {
        return Err(HarnessError::internal(format!(
            "SetNamedSecurityInfoW failed: {}",
            std::io::Error::from_raw_os_error(written as i32)
        )));
    }
    Ok(())
}

pub(crate) struct AclGrants {
    sid: PSID,
    paths: Vec<Vec<u16>>,
    lock: Arc<Mutex<()>>,
}

impl AclGrants {
    pub(crate) fn apply(
        container: &AppContainer,
        grants: &[RootGrant],
        lock: Arc<Mutex<()>>,
    ) -> HarnessResult<Self> {
        let mut applied = Self {
            sid: container.sid(),
            paths: Vec::with_capacity(grants.len()),
            lock,
        };
        let lock = Arc::clone(&applied.lock);
        let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for grant in grants {
            let path = wide(grant.path.as_os_str());
            edit_dacl(&path, applied.sid, GRANT_ACCESS, access_mask(grant.write))?;
            applied.paths.push(path);
        }
        drop(guard);
        Ok(applied)
    }
}

impl Drop for AclGrants {
    fn drop(&mut self) {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for path in &self.paths {
            let _ = edit_dacl(path, self.sid, REVOKE_ACCESS, 0);
        }
    }
}
