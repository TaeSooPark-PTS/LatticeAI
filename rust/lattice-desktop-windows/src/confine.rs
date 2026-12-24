//! Keeping the control program off the network and away from extra rights.
//!
//! Only an administrator may tell Windows to block a program, and the control
//! program must not run as one. The installer therefore sets the block once,
//! and the program checks at every start that it holds.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};
use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, FWP_E_FILTER_NOT_FOUND, HANDLE};
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows::Win32::Security::{AdjustTokenPrivileges, TOKEN_ADJUST_PRIVILEGES, TOKEN_QUERY};
use windows::Win32::System::Rpc::RPC_C_AUTHN_WINNT;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::win::{failed, wide, Owned};

const OUTSIDE: (Ipv4Addr, u16) = (Ipv4Addr::new(192, 0, 2, 1), 9);
const PROBE: Duration = Duration::from_millis(200);

/// One filter for every way a program can reach or be reached, with a key of
/// its own so that setting it again replaces it.
const LAYERS: [(GUID, GUID); 4] = [
    (
        FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c401),
    ),
    (
        FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c402),
    ),
    (
        FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
        GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c403),
    ),
    (
        FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
        GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c404),
    ),
];

fn is_blocked(tried: std::io::Result<()>) -> bool {
    tried.is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
}

/// Proves that Windows refuses this program every connection, the machine
/// itself included, and gives up all privileges it does not need.
pub fn deny_network() -> HarnessResult<()> {
    let own = SocketAddr::from((Ipv4Addr::LOCALHOST, OUTSIDE.1));
    let inside = TcpStream::connect_timeout(&own, PROBE).map(|_| ());
    let outside =
        UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|socket| socket.connect(OUTSIDE));
    if !(is_blocked(inside) && is_blocked(outside)) {
        return Err(HarnessError::unsupported(
            "desktop control, because Windows does not block the network for the control program; \
             run the installer again and allow it to make changes once",
        ));
    }
    drop_privileges()
}

/// Disables every privilege of this process.
fn drop_privileges() -> HarnessResult<()> {
    let refused = failed("give up privileges");
    let mut token = HANDLE::default();
    // SAFETY: The pseudo handle needs no closing, and `token` is writable and owned once opened.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .map_err(&refused)?;
        let token = Owned(token);
        AdjustTokenPrivileges(token.0, true, None, 0, None, None).map_err(&refused)
    }
}

struct Engine(HANDLE);

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: The engine was opened by `open` and is closed once. An open transaction is rolled back.
        unsafe { FwpmEngineClose0(self.0) };
    }
}

/// Memory that the filtering platform hands out.
struct AppId(*mut FWP_BYTE_BLOB);

impl Drop for AppId {
    fn drop(&mut self) {
        // SAFETY: The pointer came from FwpmGetAppIdFromFileName0 and is freed once.
        unsafe { FwpmFreeMemory0((&mut self.0 as *mut *mut FWP_BYTE_BLOB).cast()) };
    }
}

fn checked(what: &str, status: u32) -> HarnessResult<()> {
    match status {
        0 => Ok(()),
        status if status == ERROR_ACCESS_DENIED.0 => Err(HarnessError::denied(
            "network",
            "only an administrator may set the network block; run the installer and allow it to make changes",
        )),
        status => Err(HarnessError::backend(
            "windows",
            format!("{what}: {status:#x}"),
            false,
        )),
    }
}

impl Engine {
    fn open() -> HarnessResult<Self> {
        let mut engine = HANDLE::default();
        // SAFETY: `engine` is writable, and absent arguments select the local engine and the caller.
        let status =
            unsafe { FwpmEngineOpen0(PCWSTR::null(), RPC_C_AUTHN_WINNT, None, None, &mut engine) };
        checked("open the filtering platform", status)?;
        Ok(Self(engine))
    }

    /// Runs `change` as a whole or not at all.
    fn change(&self, change: impl Fn(&Self) -> HarnessResult<()>) -> HarnessResult<()> {
        // SAFETY: The engine is open, and the transaction is ended on every path or by closing the engine.
        checked("begin the change", unsafe {
            FwpmTransactionBegin0(self.0, 0)
        })?;
        change(self)?;
        // SAFETY: The transaction was begun above.
        checked("make the change", unsafe { FwpmTransactionCommit0(self.0) })
    }

    fn forget(&self) -> HarnessResult<()> {
        for (_, key) in &LAYERS {
            // SAFETY: The engine is open and `key` is a readable number.
            let status = unsafe { FwpmFilterDeleteByKey0(self.0, key) };
            if status != FWP_E_FILTER_NOT_FOUND.0 as u32 {
                checked("remove the network block", status)?;
            }
        }
        Ok(())
    }

    fn block(&self, app: &AppId) -> HarnessResult<()> {
        for (layer, key) in LAYERS {
            let mut condition = FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_ALE_APP_ID,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_BYTE_BLOB_TYPE,
                    Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: app.0 },
                },
            };
            let filter = FWPM_FILTER0 {
                filterKey: key,
                displayData: FWPM_DISPLAY_DATA0 {
                    name: PWSTR(w!("LatticeAI desktop control has no network").0.cast_mut()),
                    description: PWSTR::null(),
                },
                flags: FWPM_FILTER_FLAG_PERSISTENT | FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
                layerKey: layer,
                subLayerKey: FWPM_SUBLAYER_UNIVERSAL,
                weight: FWP_VALUE0 {
                    r#type: FWP_UINT8,
                    Anonymous: FWP_VALUE0_0 { uint8: 15 },
                },
                numFilterConditions: 1,
                filterCondition: &mut condition,
                action: FWPM_ACTION0 {
                    r#type: FWP_ACTION_BLOCK,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: The filter, its condition, its name and the program id all live through the call, which copies them.
            let status = unsafe { FwpmFilterAdd0(self.0, &filter, None, None) };
            checked("add the network block", status)?;
        }
        Ok(())
    }
}

/// Blocks every connection of `program` until [`remove_block`]. The installer
/// calls it with administrator rights.
pub fn install_block(program: &Path) -> HarnessResult<()> {
    let path = program
        .to_str()
        .ok_or_else(|| HarnessError::invalid("the program path is not readable text"))?;
    let path = wide(path);
    let mut app = AppId(std::ptr::null_mut());
    // SAFETY: `path` ends with a zero and `app` is writable; its memory is freed by `AppId`.
    let status = unsafe { FwpmGetAppIdFromFileName0(PCWSTR(path.as_ptr()), &mut app.0) };
    checked("find the control program", status)?;
    Engine::open()?.change(|engine| {
        engine.forget()?;
        engine.block(&app)
    })
}

/// Takes the block away again. The uninstaller calls it.
pub fn remove_block() -> HarnessResult<()> {
    Engine::open()?.change(Engine::forget)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_may_connect_is_not_cut_off() {
        assert!(deny_network().is_err());
        assert!(!is_blocked(Ok(())));
        assert!(!is_blocked(Err(ErrorKind::ConnectionRefused.into())));
    }
}
