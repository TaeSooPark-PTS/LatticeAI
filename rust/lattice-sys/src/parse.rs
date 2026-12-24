use crate::facts::{CpuTicks, GpuDevice};

pub const MIN_DEDICATED_GPU_BYTES: u64 = 512 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemInfo {
    pub total: Option<u64>,
    pub available: Option<u64>,
    pub zswap: Option<u64>,
}

pub fn meminfo(text: &str) -> MemInfo {
    let mut info = MemInfo::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(kib) = rest
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<u64>().ok())
        else {
            continue;
        };
        let bytes = kib.saturating_mul(1024);
        match key.trim() {
            "MemTotal" => info.total = Some(bytes),
            "MemAvailable" => info.available = Some(bytes),
            "Zswap" => info.zswap = Some(bytes),
            _ => {}
        }
    }
    info
}

pub fn cgroup_limit(text: &str) -> Option<u64> {
    let value = text.trim();
    if value.is_empty() || value == "max" {
        return None;
    }
    value.parse::<u64>().ok().filter(|limit| *limit > 0)
}

pub fn cpu_list_len(text: &str) -> usize {
    text.trim()
        .split(',')
        .filter(|part| !part.trim().is_empty())
        .map(|part| match part.trim().split_once('-') {
            Some((start, end)) => match (start.parse::<usize>(), end.parse::<usize>()) {
                (Ok(start), Ok(end)) if end >= start => end - start + 1,
                _ => 0,
            },
            None => usize::from(part.trim().parse::<usize>().is_ok()),
        })
        .sum()
}

pub fn cpuinfo_physical_cores(text: &str) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    let mut physical = None::<String>;
    let mut core = None::<String>;
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if let Some(core_id) = core.take() {
                seen.insert((physical.take().unwrap_or_default(), core_id));
            }
            physical = None;
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            match key.trim() {
                "physical id" => physical = Some(value.trim().to_string()),
                "core id" => core = Some(value.trim().to_string()),
                _ => {}
            }
        }
    }
    seen.len()
}

pub fn cpuinfo_model(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        let key = key.trim();
        (key == "model name" || key == "Model" || key == "Hardware")
            .then(|| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

pub fn processor_efficiency_classes(bytes: &[u8]) -> Vec<u8> {
    let mut classes = Vec::new();
    let mut offset = 0usize;
    while offset + 10 <= bytes.len() {
        let size = u32::from_ne_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
        let Ok(size) = usize::try_from(size) else {
            break;
        };
        if size < 10 || offset + size > bytes.len() {
            break;
        }
        let relationship = i32::from_ne_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]);
        if relationship == 0 {
            classes.push(bytes[offset + 9]);
        }
        offset += size;
    }
    classes
}

pub fn split_efficiency_classes(classes: &[u8]) -> (usize, usize) {
    let Some(top) = classes.iter().copied().max() else {
        return (0, 0);
    };
    let performance = classes.iter().filter(|class| **class == top).count();
    (performance, classes.len() - performance)
}

pub fn proc_stat_ticks(text: &str) -> Option<CpuTicks> {
    let line = text.lines().find(|line| line.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(|field| field.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if fields.len() < 4 {
        return None;
    }
    let total = fields
        .iter()
        .fold(0u64, |sum, tick| sum.saturating_add(*tick));
    let idle = fields[3].saturating_add(fields.get(4).copied().unwrap_or(0));
    Some(CpuTicks {
        busy: total.saturating_sub(idle),
        total,
    })
}

pub fn is_ac_power_source(source: &str) -> bool {
    source.trim() == "AC Power"
}

pub fn is_drm_card(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

pub fn hex_id(text: &str) -> Option<u16> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u16::from_str_radix(digits, 16).ok()
}

pub fn gpu_vendor(vendor: u16) -> &'static str {
    match vendor {
        0x10de => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        0x106b => "Apple",
        0x5143 => "Qualcomm",
        _ => "GPU",
    }
}

pub fn nvidia_model(information: &str) -> Option<String> {
    information.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "Model")
            .then(|| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

pub fn u64_text(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok()
}

pub fn le_bytes_u64(bytes: &[u8]) -> Option<u64> {
    match bytes.len() {
        8 => Some(u64::from_le_bytes(bytes.try_into().ok()?)),
        4 => Some(u64::from(u32::from_le_bytes(bytes.try_into().ok()?))),
        _ => None,
    }
}

pub fn usable_gpus(mut devices: Vec<GpuDevice>) -> Vec<GpuDevice> {
    const SOFTWARE: [&str; 3] = ["Basic Display", "Basic Render", "Remote Display"];
    devices.retain(|device| {
        let name = device.name.trim();
        !name.is_empty()
            && !SOFTWARE.iter().any(|marker| name.contains(marker))
            && device
                .dedicated_bytes
                .is_none_or(|bytes| bytes >= MIN_DEDICATED_GPU_BYTES)
    });
    devices.sort_by(|a, b| {
        b.dedicated_bytes
            .cmp(&a.dedicated_bytes)
            .then_with(|| a.name.cmp(&b.name))
    });
    devices.dedup_by(|a, b| a.name == b.name && a.dedicated_bytes == b.dedicated_bytes);
    devices
}

/// Thermal states from cool to critical, in the words of [`crate::PowerFacts::thermal_state`].
pub const THERMAL_STATES: [&str; 4] = ["nominal", "fair", "serious", "critical"];

/// Index into [`THERMAL_STATES`] for one thermal zone, in thousandths of a degree.
///
/// A zone without a passive, hot or critical limit says nothing about throttling.
pub fn thermal_level(temperature: i64, trips: &[(String, i64)]) -> Option<usize> {
    const NEAR_SHUTDOWN: i64 = 3_000;
    const NEAR_THROTTLE: i64 = 5_000;
    let lowest = |kinds: &[&str]| {
        trips
            .iter()
            .filter(|(kind, limit)| kinds.contains(&kind.as_str()) && *limit > 0)
            .map(|(_, limit)| *limit)
            .min()
    };
    let shutdown = lowest(&["hot", "critical"]);
    let throttle = lowest(&["passive"]);
    if temperature <= 0 || (shutdown.is_none() && throttle.is_none()) {
        return None;
    }
    Some(
        if shutdown.is_some_and(|limit| temperature >= limit - NEAR_SHUTDOWN) {
            3
        } else if throttle.is_some_and(|limit| temperature >= limit) {
            2
        } else if throttle.is_some_and(|limit| temperature >= limit - NEAR_THROTTLE) {
            1
        } else {
            0
        },
    )
}

/// Whether a kernel device message is about a power supply or a thermal zone.
pub fn is_power_uevent(message: &[u8]) -> bool {
    message.split(|byte| *byte == 0).any(|field| {
        field == b"SUBSYSTEM=power_supply".as_slice() || field == b"SUBSYSTEM=thermal".as_slice()
    })
}
