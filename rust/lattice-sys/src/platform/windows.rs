use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::JobObjects::{
    JobObjectExtendedLimitInformation, QueryInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, GlobalMemoryStatusEx, RelationProcessorCore, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::GetSystemTimes;

use crate::facts::{
    CpuTicks, CpuTopology, GpuDevice, IsaFeatures, MemoryFacts, OsInfo, PowerFacts,
};
use crate::parse;

pub fn memory() -> MemoryFacts {
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `status` is a live MEMORYSTATUSEX whose `dwLength` was set to its size, as the API requires.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    MemoryFacts {
        total: if ok { status.ullTotalPhys } else { 0 },
        available: ok.then_some(status.ullAvailPhys),
        compressed: None,
        unified: false,
        gpu_working_set_limit: None,
        container_limit: job_memory_limit(),
        pressure: None,
    }
}

fn job_memory_limit() -> Option<u64> {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let size = u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?;
    let mut returned = 0u32;
    // SAFETY: `info` is a live JOBOBJECT_EXTENDED_LIMIT_INFORMATION and `size` is its exact length; a null job handle queries the caller's own job.
    let ok = unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size,
            &mut returned,
        )
    } != 0;
    if !ok || returned < size {
        return None;
    }
    let flags = info.BasicLimitInformation.LimitFlags;
    let job = (flags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0).then_some(info.JobMemoryLimit);
    let process = (flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0).then_some(info.ProcessMemoryLimit);
    [job, process]
        .into_iter()
        .flatten()
        .filter(|limit| *limit > 0)
        .filter_map(|limit| u64::try_from(limit).ok())
        .min()
}

pub fn cpu_ticks() -> Option<CpuTicks> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: The three FILETIME out-parameters are live, writable locals.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let value =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let total = value(kernel).saturating_add(value(user));
    Some(CpuTicks {
        busy: total.saturating_sub(value(idle)),
        total,
    })
}

pub fn cpu() -> CpuTopology {
    let logical = super::logical_cpus();
    let classes = processor_core_bytes()
        .map(|bytes| parse::processor_efficiency_classes(&bytes))
        .unwrap_or_default();
    let (performance, efficiency) = parse::split_efficiency_classes(&classes);
    if performance == 0 {
        return CpuTopology {
            performance_cores: logical,
            efficiency_cores: 0,
            logical,
        };
    }
    let clamp = |value: usize| u16::try_from(value).unwrap_or(u16::MAX);
    CpuTopology {
        performance_cores: clamp(performance),
        efficiency_cores: clamp(efficiency),
        logical,
    }
}

fn processor_core_bytes() -> Option<Vec<u8>> {
    let mut length = 0u32;
    // SAFETY: A null buffer with a zero length asks only for the required size, written into the live `length`.
    unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut length);
    }
    if length == 0 || length > 1 << 22 {
        return None;
    }
    let mut buffer = vec![0u64; usize::try_from(length).ok()?.div_ceil(8)];
    let mut written = length;
    // SAFETY: `buffer` holds at least `length` bytes (8-byte aligned words) and `written` carries that capacity in.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            buffer.as_mut_ptr().cast(),
            &mut written,
        )
    } != 0;
    if !ok || written > length {
        return None;
    }
    let mut bytes = Vec::with_capacity(buffer.len() * 8);
    for word in &buffer {
        bytes.extend_from_slice(&word.to_ne_bytes());
    }
    bytes.truncate(usize::try_from(written).ok()?);
    Some(bytes)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn registry_string(subkey: &str, value: &str) -> Option<String> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut size = 0u32;
    // SAFETY: `subkey` and `value` are NUL-terminated UTF-16 strings that outlive the call; null data with a live `size` asks only for the length.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status != 0 || size == 0 || size > 4096 {
        return None;
    }
    let mut buffer = vec![0u16; usize::try_from(size).ok()?.div_ceil(2)];
    let mut written = size;
    // SAFETY: `buffer` holds at least `size` bytes and `written` carries that capacity in; the key strings outlive the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut written,
        )
    };
    if status != 0 || written > size {
        return None;
    }
    let units = usize::try_from(written).ok()? / 2;
    let slice = &buffer[..units.min(buffer.len())];
    let end = slice
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

const DISPLAY_ADAPTER_CLASS: &str =
    "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";

pub fn gpus(chip: &str, memory: &MemoryFacts) -> Vec<GpuDevice> {
    if memory.unified {
        return super::unified_gpu(chip, memory);
    }
    let devices = (0..32u32)
        .filter_map(|index| {
            let key = format!("{DISPLAY_ADAPTER_CLASS}\\{index:04}");
            let name = registry_string(&key, "DriverDesc")?;
            let dedicated = registry_bytes(&key, "HardwareInformation.qwMemorySize")
                .or_else(|| registry_bytes(&key, "HardwareInformation.MemorySize"))
                .and_then(|bytes| parse::le_bytes_u64(&bytes))
                .filter(|bytes| *bytes > 0);
            Some(GpuDevice {
                name,
                unified: false,
                dedicated_bytes: dedicated,
            })
        })
        .collect();
    parse::usable_gpus(devices)
}

fn registry_bytes(subkey: &str, value: &str) -> Option<Vec<u8>> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut buffer = [0u8; 8];
    let mut size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` is 8 writable bytes and `size` carries that length in; the key strings outlive the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_QWORD | RRF_RT_REG_DWORD | RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let size = usize::try_from(size).ok()?;
    (status == 0 && size <= buffer.len()).then(|| buffer[..size].to_vec())
}

pub fn chip() -> String {
    registry_string(
        "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0",
        "ProcessorNameString",
    )
    .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

pub fn os_info() -> OsInfo {
    let key = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let build = registry_string(key, "CurrentBuildNumber").unwrap_or_default();
    let display = registry_string(key, "DisplayVersion").unwrap_or_default();
    let version = match (build.is_empty(), display.is_empty()) {
        (false, false) => format!("{build} {display}"),
        (false, true) => build,
        (true, _) => display,
    };
    OsInfo {
        family: "windows".to_string(),
        version,
        arch: std::env::consts::ARCH.to_string(),
    }
}

pub fn isa() -> IsaFeatures {
    IsaFeatures {
        features: super::cpu_isa_features(),
    }
}

pub fn power() -> PowerFacts {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a live SYSTEM_POWER_STATUS the call fills in.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return PowerFacts::default();
    }
    PowerFacts {
        on_ac: match status.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        low_power_mode: Some(status.SystemStatusFlag == 1),
        thermal_state: None,
    }
}
