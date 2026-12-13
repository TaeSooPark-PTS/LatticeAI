use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use lattice_harness_api::HarnessResult;
use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetSecurityDescriptorDacl, GetTokenInformation, IsWellKnownSid, TokenOwner,
    TokenUser, WinBuiltinAdministratorsSid, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID, TOKEN_INFORMATION_CLASS, TOKEN_OWNER, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_APPEND_DATA, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::storage;

struct Local(HLOCAL);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `Local` only wraps pointers allocated with LocalAlloc by Win32 calls, owned solely by this value, so it is freed exactly once and only when non-null.
            unsafe { LocalFree(self.0) };
        }
    }
}

struct TokenInformation(Vec<usize>);

impl TokenInformation {
    fn get(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS, size: usize) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: `token` is a live token handle; a null buffer with zero length asks only for the required size, written into `bytes`.
        unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut bytes) };
        if (bytes as usize) < size {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; (bytes as usize).div_ceil(std::mem::size_of::<usize>())];
        // SAFETY: `buffer` holds at least `bytes` bytes, pointer-aligned for the TOKEN_* structs, and that exact length is passed.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                bytes,
                &mut bytes,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(buffer))
    }
}

struct UserSid {
    token: OwnedHandle,
    information: TokenInformation,
}

impl UserSid {
    fn current() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing, and `token` is a writable out-pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcessToken succeeded, so `token` is a fresh handle that nothing else owns.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let information =
            TokenInformation::get(&token, TokenUser, std::mem::size_of::<TOKEN_USER>())?;
        Ok(Self { token, information })
    }

    fn raw(&self) -> PSID {
        // SAFETY: `information` was filled by GetTokenInformation(TokenUser) into an aligned buffer at least size_of::<TOKEN_USER>() long, and the SID it points to lives inside that buffer.
        unsafe { (*self.information.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn is_authorized_owner(&self, owner: PSID) -> io::Result<bool> {
        // SAFETY: `owner` is non-null and borrowed from the caller's live descriptor; `self.raw()` points into this value's buffer.
        if !owner.is_null() && unsafe { EqualSid(owner, self.raw()) } != 0 {
            return Ok(true);
        }
        // SAFETY: `owner` is non-null (checked first) and borrowed from the caller's live descriptor.
        if owner.is_null() || unsafe { IsWellKnownSid(owner, WinBuiltinAdministratorsSid) } == 0 {
            return Ok(false);
        }
        let information =
            TokenInformation::get(&self.token, TokenOwner, std::mem::size_of::<TOKEN_OWNER>())?;
        // SAFETY: `information` was filled by GetTokenInformation(TokenOwner) into an aligned buffer at least size_of::<TOKEN_OWNER>() long.
        let default = unsafe { (*information.0.as_ptr().cast::<TOKEN_OWNER>()).Owner };
        // SAFETY: Both SIDs are non-null: `owner` was checked above and `default` points into the live `information` buffer.
        Ok(!default.is_null() && unsafe { EqualSid(owner, default) } != 0)
    }

    fn text(&self) -> io::Result<String> {
        let mut raw = null_mut();
        // SAFETY: `self.raw()` is a valid SID inside this value's buffer and `raw` is a writable out-pointer.
        if unsafe { ConvertSidToStringSidW(self.raw(), &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _allocation = Local(raw.cast());
        let result: Vec<u16> = (0..184)
            // SAFETY: `raw` is a NUL-terminated SID string kept alive by `_allocation`, and `take_while` stops at the terminator before any read past it.
            .map(|index| unsafe { *raw.add(index) })
            .take_while(|unit| *unit != 0)
            .collect();
        String::from_utf16(&result)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }
}

fn restrict(file: &File, directory: bool) -> io::Result<()> {
    let metadata = file.metadata()?;
    if metadata.is_dir() != directory
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected file type or reparse point",
        ));
    }
    let sid = UserSid::current()?;
    let mut owner = null_mut();
    let mut owner_descriptor = Local(null_mut());
    let handle = file.as_raw_handle();
    // SAFETY: `handle` is borrowed from the live `file`; only the owner SID and its descriptor are requested, into writable locals.
    let result = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut owner_descriptor.0,
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    if !sid.is_authorized_owner(owner)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "object is owned by another user",
        ));
    }
    let inherits = if directory { "OICI" } else { "" };
    let descriptor: Vec<u16> = format!(
        "D:P(A;{inherits};FA;;;{})(A;{inherits};FA;;;SY)",
        sid.text()?
    )
    .encode_utf16()
    .chain([0])
    .collect();
    let mut restricted = Local(null_mut());
    // SAFETY: `descriptor` is a live NUL-terminated SDDL string and `restricted.0` is a writable out-pointer whose allocation `restricted` will free.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            descriptor.as_ptr(),
            SDDL_REVISION_1,
            &mut restricted.0,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl = null_mut();
    // SAFETY: `restricted.0` is the descriptor just built from SDDL and the three out-parameters are writable locals.
    if unsafe { GetSecurityDescriptorDacl(restricted.0, &mut present, &mut dacl, &mut defaulted) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    if present == 0 || dacl.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private DACL missing",
        ));
    }
    // SAFETY: `handle` is borrowed from the live `file` and `dacl` points into `restricted`, which outlives the call.
    let result = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            null(),
        )
    };
    if result != 0 {
        return Err(io::Error::other(format!(
            "set protected DACL: {}",
            io::Error::from_raw_os_error(result as i32)
        )));
    }
    Ok(())
}

fn open_for_acl(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub fn ensure_private_dir(path: &Path, _mode: u32, owner: u32) -> HarnessResult<()> {
    let result = (|| {
        if owner != crate::current_uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "foreign process",
            ));
        }
        fs::create_dir_all(path)?;
        restrict(&open_for_acl(path)?, true)
    })();
    result.map_err(|error| storage(&format!("protect directory {}", path.display()), error))
}

pub fn open_private_append(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .access_mode(
            FILE_APPEND_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC | SYNCHRONIZE,
        )
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    restrict(&file, false)?;
    Ok(file)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> HarnessResult<()> {
    let result = (|| {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
        match open_for_acl(path) {
            Ok(file) => restrict(&file, false)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        restrict(&open_for_acl(temp.path())?, false)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    })();
    result.map_err(|error| storage(&format!("write {}", path.display()), error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{
        GetAce, GetSecurityDescriptorControl, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER,
        SE_DACL_PROTECTED,
    };

    #[test]
    fn private_storage_has_a_trusted_owner_and_a_protected_dacl() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("private");
        ensure_private_dir(&dir, super::super::PRIVATE_DIR_MODE, crate::current_uid())
            .expect("private dir");
        let path = dir.join("state");
        atomic_write(&path, b"secret").expect("private file");
        for path in [&dir, &path] {
            let file = open_for_acl(path).expect("open");
            let mut owner = null_mut();
            let mut acl = null_mut();
            let mut descriptor = Local(null_mut());
            assert_eq!(
                // SAFETY: `file` is open for the duration of the call and the DACL and descriptor out-pointers are writable locals.
                unsafe {
                    GetSecurityInfo(
                        file.as_raw_handle(),
                        SE_FILE_OBJECT,
                        OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                        &mut owner,
                        null_mut(),
                        &mut acl,
                        null_mut(),
                        &mut descriptor.0,
                    )
                },
                0
            );
            let user = UserSid::current().expect("current user");
            assert!(user.is_authorized_owner(owner).expect("trusted owner"));
            assert!(!acl.is_null());
            let mut control = 0;
            let mut revision = 0;
            assert_ne!(
                // SAFETY: `descriptor.0` is the live descriptor returned above and the out-parameters are writable locals.
                unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) },
                0
            );
            assert_ne!(control & SE_DACL_PROTECTED, 0);
            // SAFETY: `acl` points into the live descriptor returned by GetSecurityInfo.
            assert_eq!(unsafe { (*acl).AceCount }, 2);
            let mut has_user = false;
            let mut has_system = false;
            for index in 0..2 {
                let mut ace = null_mut();
                // SAFETY: `acl` is live and `index` is below its AceCount, checked just above.
                assert_ne!(unsafe { GetAce(acl, index, &mut ace) }, 0);
                assert!(!ace.is_null());
                // SAFETY: `ace` is non-null and points at an ACE header inside the live ACL.
                assert_eq!(unsafe { (*ace.cast::<ACE_HEADER>()).AceType }, 0);
                let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                // SAFETY: The ACE type is ACCESS_ALLOWED (0), so the ACCESS_ALLOWED_ACE layout applies and SidStart lies inside the ACE.
                let sid = unsafe { std::ptr::addr_of_mut!((*allowed).SidStart).cast() };
                // SAFETY: `sid` points into the live ACE and `user.raw()` into the live token buffer.
                has_user |= unsafe { EqualSid(sid, user.raw()) } != 0;
                // SAFETY: `sid` points into the live ACE.
                has_system |= unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0;
            }
            assert!(has_user && has_system);
        }
    }
}
