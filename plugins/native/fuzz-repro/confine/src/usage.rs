//! What a run uses, and which limit that breaks.

use std::path::{Path, PathBuf};

use crate::{Limits, Stop};

/// One look at a running group of programs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub cpu_ms: u64,
    pub memory_kib: u64,
    pub processes: u32,
}

/// Most files and folders in the writable folders. A program that makes more is filling the disk.
const MAX_ENTRIES: u64 = 100_000;

/// The limit that `usage` breaks, if any.
pub(crate) fn exceeded(usage: Usage, wall_ms: u64, limits: &Limits) -> Option<Stop> {
    if usage.memory_kib > limits.memory_mib.saturating_mul(1024) {
        Some(Stop::Memory)
    } else if usage.processes > limits.processes {
        Some(Stop::Processes)
    } else if usage.cpu_ms > limits.cpu_ms {
        Some(Stop::Cpu)
    } else if wall_ms > limits.wall_ms {
        Some(Stop::Wall)
    } else {
        None
    }
}

/// Whether the writable folders hold more than `disk_mib`.
pub(crate) fn disk_full(folders: &[PathBuf], disk_mib: u64) -> bool {
    let limit = disk_mib.saturating_mul(1024 * 1024);
    let mut seen = Seen::default();
    folders
        .iter()
        .any(|folder| !fits(folder, limit, &mut seen, 0))
}

#[derive(Default)]
struct Seen {
    bytes: u64,
    entries: u64,
}

/// Deepest folder that is looked into. The system allows deeper ones only with effort.
const MAX_DEPTH: u32 = 64;

fn fits(folder: &Path, limit: u64, seen: &mut Seen, depth: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return true;
    };
    for entry in entries.flatten() {
        let Ok(found) = entry.metadata() else {
            continue;
        };
        seen.entries += 1;
        if found.is_file() {
            seen.bytes = seen.bytes.saturating_add(found.len());
        }
        if seen.bytes > limit || seen.entries > MAX_ENTRIES || depth > MAX_DEPTH {
            return false;
        }
        if found.is_dir() && !fits(&entry.path(), limit, seen, depth + 1) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_broken_limit_is_named() {
        let limits = Limits::default();
        let fine = Usage {
            cpu_ms: 10,
            memory_kib: 10,
            processes: 1,
        };
        assert_eq!(exceeded(fine, 0, &limits), None);
        assert_eq!(
            exceeded(fine, limits.wall_ms + 1, &limits),
            Some(Stop::Wall)
        );
        let busy = Usage {
            cpu_ms: limits.cpu_ms + 1,
            ..fine
        };
        assert_eq!(exceeded(busy, 0, &limits), Some(Stop::Cpu));
        let big = Usage {
            memory_kib: limits.memory_mib * 1024 + 1,
            ..busy
        };
        assert_eq!(exceeded(big, 0, &limits), Some(Stop::Memory));
        let many = Usage {
            processes: limits.processes + 1,
            ..fine
        };
        assert_eq!(exceeded(many, 0, &limits), Some(Stop::Processes));
    }
}
