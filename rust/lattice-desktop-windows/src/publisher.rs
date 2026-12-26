//! Who signed a program, asked of Windows without going online.

use std::fs::File;
use std::os::windows::io::AsRawHandle;

use sha2::{Digest, Sha256};
use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    HANDLE, HWND, TRUST_E_BAD_DIGEST, TRUST_E_NOSIGNATURE, TRUST_E_PROVIDER_UNKNOWN,
    TRUST_E_SUBJECT_FORM_UNKNOWN,
};
use windows::Win32::Security::Cryptography::Catalog::{
    CryptCATAdminAcquireContext2, CryptCATAdminCalcHashFromFileHandle2,
    CryptCATAdminEnumCatalogFromHash, CryptCATAdminReleaseCatalogContext,
    CryptCATAdminReleaseContext, CryptCATCatalogInfoFromContext, CATALOG_INFO,
};
use windows::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_CATALOG_INFO, WINTRUST_DATA,
    WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_CATALOG,
    WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

use crate::process::hex;
use crate::win::{text, wide};

/// What Windows knows about the signature of a file.
pub(crate) enum Publisher {
    /// SHA-256 of the certificate that signed it.
    Known([u8; 32]),
    /// The file no longer matches its signature.
    Broken,
    None,
}

pub(crate) fn of(file: &File, path: &str) -> Publisher {
    let path = wide(path);
    let file = HANDLE(file.as_raw_handle());
    let mut embedded = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path.as_ptr()),
        hFile: file,
        ..Default::default()
    };
    let subject = WINTRUST_DATA_0 {
        pFile: &mut embedded,
    };
    match verify(WTD_CHOICE_FILE.0, subject) {
        Ok(certificate) => Publisher::Known(certificate),
        Err(status) if status == TRUST_E_BAD_DIGEST.0 => Publisher::Broken,
        Err(status)
            if [
                TRUST_E_NOSIGNATURE.0,
                TRUST_E_SUBJECT_FORM_UNKNOWN.0,
                TRUST_E_PROVIDER_UNKNOWN.0,
            ]
            .contains(&status) =>
        {
            in_catalog(file, &path).map_or(Publisher::None, Publisher::Known)
        }
        Err(_) => Publisher::None,
    }
}

/// Runs one check and returns the certificate or the status of the refusal.
fn verify(choice: u32, subject: WINTRUST_DATA_0) -> Result<[u8; 32], i32> {
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: windows::Win32::Security::WinTrust::WINTRUST_DATA_UNION_CHOICE(choice),
        Anonymous: subject,
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action: GUID = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let nobody = HWND(-1isize as *mut _);
    // SAFETY: `data` and everything it points to stay alive for both calls, and the second one frees the state of the first.
    unsafe {
        let status = WinVerifyTrust(
            nobody,
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        );
        let certificate = (status == 0).then(|| signer(data.hWVTStateData)).flatten();
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(
            nobody,
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        );
        certificate.ok_or(if status == 0 {
            TRUST_E_NOSIGNATURE.0
        } else {
            status
        })
    }
}

/// SHA-256 of the certificate of the first signer.
///
/// # Safety
/// `state` must come from a successful check that is not closed yet.
unsafe fn signer(state: HANDLE) -> Option<[u8; 32]> {
    // SAFETY: Each call takes what the one before returned, checked for null, and the certificate stays alive until the state is closed.
    unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
        if signer.is_null() {
            return None;
        }
        let certificate = WTHelperGetProvCertFromChain(signer, 0).as_ref()?;
        let context = certificate.pCert.as_ref()?;
        let bytes =
            std::slice::from_raw_parts(context.pbCertEncoded, context.cbCertEncoded as usize);
        Some(Sha256::digest(bytes).into())
    }
}

struct CatalogAdmin(isize);

impl Drop for CatalogAdmin {
    fn drop(&mut self) {
        // SAFETY: The context is open and closed only here.
        let _ = unsafe { CryptCATAdminReleaseContext(self.0, 0) };
    }
}

/// Programs of Windows itself carry their signature in a separate catalog.
fn in_catalog(file: HANDLE, path: &[u16]) -> Option<[u8; 32]> {
    let mut admin = CatalogAdmin(0);
    // SAFETY: `admin` receives the context that its drop releases.
    unsafe { CryptCATAdminAcquireContext2(&mut admin.0, None, w!("SHA256"), None, None) }.ok()?;
    let mut hash = [0u8; 32];
    let mut length = hash.len() as u32;
    // SAFETY: `hash` is writable for `length` bytes, and `file` is open for reading.
    unsafe {
        CryptCATAdminCalcHashFromFileHandle2(
            admin.0,
            file,
            &mut length,
            Some(hash.as_mut_ptr()),
            None,
        )
    }
    .ok()?;
    // SAFETY: The context is open and the hash complete.
    let entry = unsafe { CryptCATAdminEnumCatalogFromHash(admin.0, &hash, None, None) };
    if entry == 0 {
        return None;
    }
    let mut info = CATALOG_INFO {
        cbStruct: size_of::<CATALOG_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` is the open catalog that is released right after.
    let known = unsafe {
        let known = CryptCATCatalogInfoFromContext(entry, &mut info, 0);
        let _ = CryptCATAdminReleaseCatalogContext(admin.0, entry, 0);
        known
    };
    known.ok()?;
    let catalog = wide(&text(&info.wszCatalogFile));
    let mut tag = wide(&hex(&hash).to_uppercase());
    let mut member = WINTRUST_CATALOG_INFO {
        cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
        pcwszCatalogFilePath: PCWSTR(catalog.as_ptr()),
        pcwszMemberTag: PCWSTR(PWSTR(tag.as_mut_ptr()).0),
        pcwszMemberFilePath: PCWSTR(path.as_ptr()),
        hMemberFile: file,
        pbCalculatedFileHash: hash.as_mut_ptr(),
        cbCalculatedFileHash: length,
        hCatAdmin: admin.0,
        ..Default::default()
    };
    verify(
        WTD_CHOICE_CATALOG.0,
        WINTRUST_DATA_0 {
            pCatalog: &mut member,
        },
    )
    .ok()
}
