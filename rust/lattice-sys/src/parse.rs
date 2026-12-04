use crate::facts::CpuTicks;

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
