use std::ffi::CString;

use crate::facts::{
    CpuTicks, CpuTopology, IsaFeatures, MemoryFacts, MemoryPressure, OsInfo, PowerFacts,
};

extern "C" {
    fn mach_host_self() -> libc::mach_port_t;
    static mach_task_self_: libc::mach_port_t;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *const std::ffi::c_void;
    fn IOPSGetProvidingPowerSourceType(
        snapshot: *const std::ffi::c_void,
    ) -> *const std::ffi::c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringGetCString(
        string: *const std::ffi::c_void,
        buffer: *mut std::ffi::c_char,
        size: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(object: *const std::ffi::c_void);
}

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

fn sysctl_bytes(name: &str) -> Option<Vec<u8>> {
    let cname = CString::new(name).ok()?;
    let mut len: libc::size_t = 0;
    // SAFETY: `cname` is a live NUL-terminated C string; passing a null buffer with a valid `len` out-pointer asks sysctl only for the size.
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len == 0 || len > 4096 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` owns exactly `len` writable bytes and `len` is passed by pointer so sysctl never writes past it; `cname` outlives the call.
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len > buf.len() {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let bytes = sysctl_bytes(name)?;
    match bytes.len() {
        8 => Some(u64::from_ne_bytes(bytes.as_slice().try_into().ok()?)),
        4 => Some(u64::from(u32::from_ne_bytes(
            bytes.as_slice().try_into().ok()?,
        ))),
        _ => None,
    }
}

fn sysctl_string(name: &str) -> Option<String> {
    let bytes = sysctl_bytes(name)?;
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn host_port() -> libc::mach_port_t {
    static PORT: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
    // SAFETY: `mach_host_self` takes no arguments and returns a send right for the current host; it has no preconditions.
    *PORT.get_or_init(|| unsafe { mach_host_self() })
}

fn vm_statistics() -> Option<libc::vm_statistics64> {
    let mut stats = std::mem::MaybeUninit::<libc::vm_statistics64>::zeroed();
    let capacity =
        std::mem::size_of::<libc::vm_statistics64>() / std::mem::size_of::<libc::integer_t>();
    let mut count = libc::mach_msg_type_number_t::try_from(capacity).ok()?;
    // SAFETY: `stats` is a properly sized `vm_statistics64` buffer and `count` holds its capacity in `integer_t` units, which is the contract `host_statistics64` requires.
    let rc = unsafe {
        libc::host_statistics64(
            host_port(),
            libc::HOST_VM_INFO64,
            stats.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if rc != libc::KERN_SUCCESS || count == 0 || usize::try_from(count).ok()? > capacity {
        return None;
    }
    // SAFETY: `host_statistics64` returned KERN_SUCCESS with a count that fits the buffer, so the kernel initialised the struct.
    Some(unsafe { stats.assume_init() })
}

pub fn memory() -> MemoryFacts {
    let total = sysctl_u64("hw.memsize").unwrap_or(0);
    let page = sysctl_u64("hw.pagesize")
        .filter(|size| *size > 0)
        .unwrap_or(16_384);
    let stats = vm_statistics();
    let available = stats.map(|stats| {
        let pages = u64::from(stats.free_count)
            + u64::from(stats.inactive_count)
            + u64::from(stats.purgeable_count);
        pages.saturating_mul(page).min(total)
    });
    let compressed = stats.map(|stats| u64::from(stats.compressor_page_count).saturating_mul(page));
    let pressure = sysctl_u64("kern.memorystatus_vm_pressure_level").and_then(pressure_from_level);
    MemoryFacts {
        total,
        available,
        compressed,
        unified: sysctl_u64("hw.optional.arm64") == Some(1),
        gpu_working_set_limit: metal_working_set(),
        container_limit: None,
        pressure,
    }
}

fn metal_working_set() -> Option<u64> {
    static LIMIT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        use objc2_metal::MTLDevice;

        objc2_metal::MTLCreateSystemDefaultDevice()
            .map(|device| device.recommendedMaxWorkingSetSize())
            .filter(|bytes| *bytes > 0)
    })
}

/// Processor time since the start, summed over the processors. The per-processor counters are
/// read because the kernel may answer the host-wide ones from a copy when asked often.
pub fn cpu_ticks() -> Option<CpuTicks> {
    const STATES: usize = libc::CPU_STATE_MAX as usize;
    let mut processors: libc::natural_t = 0;
    let mut info: libc::processor_info_array_t = std::ptr::null_mut();
    let mut count: libc::mach_msg_type_number_t = 0;
    // SAFETY: the three out pointers are valid for writes, and `host_processor_info` fills them only when it returns KERN_SUCCESS.
    let rc = unsafe {
        libc::host_processor_info(
            host_port(),
            libc::PROCESSOR_CPU_LOAD_INFO,
            &mut processors,
            &mut info,
            &mut count,
        )
    };
    if rc != libc::KERN_SUCCESS || info.is_null() {
        return None;
    }
    let words = usize::try_from(count).ok()?;
    // SAFETY: on KERN_SUCCESS the kernel mapped `count` initialised `integer_t` words at `info`, and nothing else refers to them.
    let ticks: Vec<u32> = unsafe { std::slice::from_raw_parts(info, words) }
        .iter()
        .map(|word| word.cast_unsigned())
        .collect();
    // SAFETY: `info` is the mapping of `count` words that the kernel gave to this task above, and it is not used after this call.
    unsafe {
        libc::vm_deallocate(
            mach_task_self_,
            info as libc::vm_address_t,
            words * std::mem::size_of::<libc::integer_t>(),
        );
    }
    if processors == 0 || words != usize::try_from(processors).ok()? * STATES {
        return None;
    }
    let idle_state = usize::try_from(libc::CPU_STATE_IDLE).ok()?;
    let (mut total, mut idle) = (0u64, 0u64);
    for processor in ticks.as_chunks::<STATES>().0 {
        idle = idle.saturating_add(u64::from(processor[idle_state]));
        total = processor
            .iter()
            .fold(total, |sum, tick| sum.saturating_add(u64::from(*tick)));
    }
    Some(CpuTicks {
        busy: total.saturating_sub(idle),
        total,
    })
}

fn pressure_from_level(level: u64) -> Option<MemoryPressure> {
    match level {
        1 => Some(MemoryPressure::Normal),
        2 => Some(MemoryPressure::Warning),
        4 => Some(MemoryPressure::Critical),
        _ => None,
    }
}

pub fn cpu() -> CpuTopology {
    let logical = super::logical_cpus();
    let performance = sysctl_u64("hw.perflevel0.physicalcpu");
    let efficiency = sysctl_u64("hw.perflevel1.physicalcpu");
    let physical = sysctl_u64("hw.physicalcpu");
    let clamp = |value: u64| u16::try_from(value).unwrap_or(u16::MAX);
    match (performance, efficiency) {
        (Some(p), e) => CpuTopology {
            performance_cores: clamp(p),
            efficiency_cores: clamp(e.unwrap_or(0)),
            logical,
        },
        (None, _) => CpuTopology {
            performance_cores: physical.map(clamp).unwrap_or(logical),
            efficiency_cores: 0,
            logical,
        },
    }
}

pub fn chip() -> String {
    sysctl_string("machdep.cpu.brand_string").unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

pub fn os_info() -> OsInfo {
    OsInfo {
        family: "macos".to_string(),
        version: sysctl_string("kern.osproductversion").unwrap_or_default(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

pub fn isa() -> IsaFeatures {
    IsaFeatures {
        features: super::cpu_isa_features(),
    }
}

pub fn power() -> PowerFacts {
    use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};

    let info = NSProcessInfo::processInfo();
    let thermal = match info.thermalState() {
        NSProcessInfoThermalState::Nominal => Some("nominal"),
        NSProcessInfoThermalState::Fair => Some("fair"),
        NSProcessInfoThermalState::Serious => Some("serious"),
        NSProcessInfoThermalState::Critical => Some("critical"),
        _ => None,
    };
    PowerFacts {
        thermal_state: thermal.map(str::to_owned),
        low_power_mode: Some(info.isLowPowerModeEnabled()),
        on_ac: providing_power_source().map(|source| crate::parse::is_ac_power_source(&source)),
    }
}

fn providing_power_source() -> Option<String> {
    // SAFETY: `IOPSCopyPowerSourcesInfo` takes no arguments; the returned CF object is owned here and released below.
    let snapshot = unsafe { IOPSCopyPowerSourcesInfo() };
    if snapshot.is_null() {
        return None;
    }
    // SAFETY: `snapshot` was checked non-null and stays alive until the CFRelease below; the returned string is borrowed from it.
    let source = unsafe { IOPSGetProvidingPowerSourceType(snapshot) };
    let mut buffer = [0u8; 64];
    let copied = !source.is_null()
        // SAFETY: `source` is non-null and borrowed from the live snapshot; `buffer` is 64 writable bytes and its exact length is passed.
        && unsafe {
            CFStringGetCString(
                source,
                buffer.as_mut_ptr().cast(),
                isize::try_from(buffer.len()).unwrap_or(0),
                CF_STRING_ENCODING_UTF8,
            )
        } != 0;
    // SAFETY: `snapshot` came from a Copy function, is non-null, and is released exactly once after its last use.
    unsafe { CFRelease(snapshot) };
    if !copied {
        return None;
    }
    std::ffi::CStr::from_bytes_until_nul(&buffer)
        .ok()
        .map(|text| text.to_string_lossy().into_owned())
        .filter(|text| !text.is_empty())
}
