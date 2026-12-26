//! Keeping the control program off the network and away from extra rights, and the programs that
//! Lattice starts on this machine.
//!
//! Only an administrator may tell Windows to block a program, and the control
//! program must not run as one. The installer therefore sets the block once,
//! and the program checks at every start that it holds.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_sys::held;
use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    LocalFree, ERROR_ACCESS_DENIED, FWP_E_FILTER_NOT_FOUND, FWP_E_SUBLAYER_NOT_FOUND, HANDLE,
    HLOCAL,
};
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, PSECURITY_DESCRIPTOR, TOKEN_ADJUST_PRIVILEGES, TOKEN_QUERY,
};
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

/// The same for programs that gave up the group of [`held::GIVEN_UP`]: first the filter that lets
/// all others pass, then the one that blocks.
const HELD_LAYERS: [(GUID, [GUID; 2]); 2] = [
    (
        FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        [
            GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c407),
            GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c405),
        ],
    ),
    (
        FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        [
            GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c408),
            GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c406),
        ],
    ),
];
/// The place where the filters above are looked at together. The first that fits decides there, and
/// a block of the firewall still counts.
const HELD_PLACE: GUID = GUID::from_u128(0x5b1d_70a4_33c5_4f0e_9a52_0d6b_7a10_c409);

fn is_blocked(tried: std::io::Result<()>) -> bool {
    tried.is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
}

/// Proves that Windows refuses this program every connection, the machine
/// itself included, and gives up all privileges it does not need.
pub fn deny_network() -> HarnessResult<()> {
    let own = SocketAddr::from((Ipv4Addr::LOCALHOST, OUTSIDE.1));
    let inside = TcpStream::connect_timeout(&own, PROBE).map(|_| ());
    // WHY: Windows applies its rules to a datagram only when it is sent, and drops it without a word.
    let outside = TcpStream::connect_timeout(&SocketAddr::from(OUTSIDE), PROBE).map(|_| ());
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

/// What a filter does where it fits.
struct Rule {
    action: FWP_ACTION_TYPE,
    place: GUID,
    weight: u8,
    flags: FWPM_FILTER_FLAGS,
}

impl Rule {
    const BLOCK: Self = Self {
        action: FWP_ACTION_BLOCK,
        place: FWPM_SUBLAYER_UNIVERSAL,
        weight: 15,
        flags: FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
    };
    /// Any block elsewhere counts more than this.
    const PASS: Self = Self {
        action: FWP_ACTION_PERMIT,
        place: HELD_PLACE,
        weight: 15,
        flags: FWPM_FILTER_FLAG_NONE,
    };
    const KEEP: Self = Self {
        place: HELD_PLACE,
        weight: 0,
        ..Self::BLOCK
    };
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

/// Who a rule is about, in the form in which Windows compares it with a program.
struct Who {
    descriptor: PSECURITY_DESCRIPTOR,
    blob: FWP_BYTE_BLOB,
}

impl Who {
    /// Programs that have a group and did not give it up.
    fn member(group: &str) -> HarnessResult<Self> {
        let rule = wide(&format!("O:SYG:SYD:(A;;CC;;;{group})"));
        let mut who = Self {
            descriptor: PSECURITY_DESCRIPTOR::default(),
            blob: FWP_BYTE_BLOB::default(),
        };
        // SAFETY: The text ends with a zero, and both out-pointers are writable.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(rule.as_ptr()),
                SDDL_REVISION_1,
                &mut who.descriptor,
                Some(&mut who.blob.size),
            )
        }
        .map_err(failed("describe the programs to keep here"))?;
        who.blob.data = who.descriptor.0.cast();
        Ok(who)
    }

    fn condition(&mut self) -> FWPM_FILTER_CONDITION0 {
        FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_USER_ID,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_SECURITY_DESCRIPTOR_TYPE,
                Anonymous: FWP_CONDITION_VALUE0_0 { sd: &mut self.blob },
            },
        }
    }
}

impl Drop for Who {
    fn drop(&mut self) {
        // SAFETY: The descriptor came from the call that says to free it this way, once.
        unsafe { LocalFree(Some(HLOCAL(self.descriptor.0))) };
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
        let held = HELD_LAYERS.iter().flat_map(|(_, keys)| keys);
        for key in LAYERS.iter().map(|(_, key)| key).chain(held) {
            // SAFETY: The engine is open and `key` is a readable number.
            let status = unsafe { FwpmFilterDeleteByKey0(self.0, key) };
            if status != FWP_E_FILTER_NOT_FOUND.0 as u32 {
                checked("remove the network block", status)?;
            }
        }
        // SAFETY: The engine is open and the key is a readable number.
        let status = unsafe { FwpmSubLayerDeleteByKey0(self.0, &HELD_PLACE) };
        if status == FWP_E_SUBLAYER_NOT_FOUND.0 as u32 {
            return Ok(());
        }
        checked("remove the network block", status)
    }

    fn block(&self, app: &AppId) -> HarnessResult<()> {
        let mut program = [FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_APP_ID,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_BYTE_BLOB_TYPE,
                Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: app.0 },
            },
        }];
        let name = w!("LatticeAI desktop control has no network");
        for (layer, key) in LAYERS {
            self.add(layer, key, name, &mut program, Rule::BLOCK)?;
        }
        Ok(())
    }

    /// Closes everything but this machine to programs of a person who is signed in and that gave
    /// up the group. Services do not work for a person, so the rule leaves them alone.
    fn keep_here(&self) -> HarnessResult<()> {
        let name = w!("Programs started by LatticeAI stay on this machine");
        let place = FWPM_SUBLAYER0 {
            subLayerKey: HELD_PLACE,
            displayData: FWPM_DISPLAY_DATA0 {
                name: PWSTR(name.0.cast_mut()),
                description: PWSTR::null(),
            },
            flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
            weight: u16::MAX,
            ..Default::default()
        };
        // SAFETY: The structure and its name live through the call, which copies them.
        let status = unsafe { FwpmSubLayerAdd0(self.0, &place, None) };
        checked("add the network block", status)?;
        let (mut free, mut person) = (Who::member(held::GIVEN_UP)?, Who::member("IU")?);
        let mut others = [free.condition()];
        let mut held = [
            person.condition(),
            FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_FLAGS,
                matchType: FWP_MATCH_FLAGS_NONE_SET,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_UINT32,
                    Anonymous: FWP_CONDITION_VALUE0_0 {
                        uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                    },
                },
            },
        ];
        for (layer, [pass, block]) in HELD_LAYERS {
            self.add(layer, pass, name, &mut others, Rule::PASS)?;
            self.add(layer, block, name, &mut held, Rule::KEEP)?;
        }
        Ok(())
    }

    fn add(
        &self,
        layer: GUID,
        key: GUID,
        name: PCWSTR,
        conditions: &mut [FWPM_FILTER_CONDITION0],
        rule: Rule,
    ) -> HarnessResult<()> {
        let filter = FWPM_FILTER0 {
            filterKey: key,
            displayData: FWPM_DISPLAY_DATA0 {
                name: PWSTR(name.0.cast_mut()),
                description: PWSTR::null(),
            },
            flags: FWPM_FILTER_FLAG_PERSISTENT | rule.flags,
            layerKey: layer,
            subLayerKey: rule.place,
            weight: FWP_VALUE0 {
                r#type: FWP_UINT8,
                Anonymous: FWP_VALUE0_0 { uint8: rule.weight },
            },
            numFilterConditions: conditions.len() as u32,
            filterCondition: conditions.as_mut_ptr(),
            action: FWPM_ACTION0 {
                r#type: rule.action,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: The filter, its conditions, their values and its name all live through the call, which copies them.
        let status = unsafe { FwpmFilterAdd0(self.0, &filter, None, None) };
        checked("add the network block", status)
    }
}

/// Blocks every connection of `program`, and those that leave this machine of every program that
/// [`held::run`] starts, until [`remove_block`]. The installer calls it with administrator rights.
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
        engine.block(&app)?;
        engine.keep_here()
    })
}

/// Takes the blocks away again. The uninstaller calls it.
pub fn remove_block() -> HarnessResult<()> {
    Engine::open()?.change(Engine::forget)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_understands_who_is_kept_here() {
        for group in [held::GIVEN_UP, "IU"] {
            assert!(Who::member(group).expect("rule").blob.size > 0);
        }
    }

    #[test]
    fn a_program_that_may_connect_is_not_cut_off() {
        assert!(deny_network().is_err());
        assert!(!is_blocked(Ok(())));
        assert!(!is_blocked(Err(ErrorKind::ConnectionRefused.into())));
    }
}
