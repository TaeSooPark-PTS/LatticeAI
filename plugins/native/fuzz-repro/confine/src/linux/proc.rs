//! What the programs of a run use, read from `/proc`.

use std::collections::BTreeSet;
use std::fs;

use crate::usage::Usage;

struct Entry {
    pid: i32,
    parent: i32,
    group: i32,
    zombie: bool,
    ticks: u64,
    resident_pages: u64,
}

/// Reads the numbers after the program name, which may itself hold spaces and brackets.
fn parse(pid: i32, stat: &str) -> Option<Entry> {
    let (_, rest) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    let number = |index: usize| {
        fields
            .get(index)
            .and_then(|field| field.parse::<i64>().ok())
    };
    let ticks = (11..=14).filter_map(number).sum::<i64>();
    Some(Entry {
        pid,
        parent: i32::try_from(number(1)?).ok()?,
        group: i32::try_from(number(2)?).ok()?,
        zombie: fields.first() == Some(&"Z"),
        ticks: u64::try_from(ticks).ok()?,
        resident_pages: u64::try_from(number(21)?).unwrap_or(0),
    })
}

fn entries() -> Vec<Entry> {
    let Ok(folders) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    folders
        .flatten()
        .filter_map(|folder| {
            let pid = folder.file_name().to_str()?.parse().ok()?;
            parse(pid, &fs::read_to_string(folder.path().join("stat")).ok()?)
        })
        .collect()
}

/// Everything that descends from `root` or shares its process group.
fn run_of(root: i32) -> Vec<Entry> {
    let mut entries = entries();
    let mut members = BTreeSet::from([root]);
    loop {
        let before = members.len();
        for entry in &entries {
            if entry.group == root || members.contains(&entry.parent) {
                members.insert(entry.pid);
            }
        }
        if members.len() == before {
            break;
        }
    }
    entries.retain(|entry| members.contains(&entry.pid));
    entries
}

pub(super) fn members(root: i32) -> Vec<i32> {
    run_of(root).into_iter().map(|entry| entry.pid).collect()
}

fn shared_pages(pid: i32) -> u64 {
    fs::read_to_string(format!("/proc/{pid}/statm"))
        .ok()
        .and_then(|text| text.split_ascii_whitespace().nth(2)?.parse().ok())
        .unwrap_or(0)
}

/// What the run uses now. Memory that several programs share counts once.
pub(super) fn usage(root: i32, ticks_per_second: u64, page_kib: u64) -> Usage {
    let run = run_of(root);
    let alive = || run.iter().filter(|entry| !entry.zombie);
    let pages = match alive().count() {
        0 | 1 => alive().map(|entry| entry.resident_pages).sum(),
        _ => {
            let shared: Vec<u64> = alive().map(|entry| shared_pages(entry.pid)).collect();
            let own: u64 = alive()
                .zip(&shared)
                .map(|(entry, shared)| entry.resident_pages.saturating_sub(*shared))
                .sum();
            own + shared.iter().max().copied().unwrap_or(0)
        }
    };
    Usage {
        cpu_ms: run.iter().map(|entry| entry.ticks).sum::<u64>() * 1000 / ticks_per_second.max(1),
        memory_kib: pages.saturating_mul(page_kib),
        processes: u32::try_from(alive().count()).unwrap_or(u32::MAX),
    }
}

/// Tasks that belong to this user, which the limit on processes counts from.
pub(super) fn tasks_of_user(uid: u32) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(folders) = fs::read_dir("/proc") else {
        return 0;
    };
    folders
        .flatten()
        .filter(|folder| folder.metadata().is_ok_and(|found| found.uid() == uid))
        .filter_map(|folder| fs::read_dir(folder.path().join("task")).ok())
        .map(|tasks| tasks.count() as u64)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_names_with_brackets_do_not_confuse_the_numbers() {
        let line = "42 (a) b (c)) S 7 40 40 0 -1 4194560 1 2 3 4 10 20 3 4 20 0 1 0 99 1000 55 1";
        let entry = parse(42, line);
        assert!(entry.is_some_and(|entry| {
            entry.parent == 7
                && entry.group == 40
                && entry.ticks == 37
                && entry.resident_pages == 55
                && !entry.zombie
        }));
        assert!(parse(1, "broken").is_none());
    }
}
