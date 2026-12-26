//! Writes core files.

use lattice_pack_sdk::PackResult;
use pack_mask::Masker;

use super::{Copy, Sieve};
use crate::core::{
    mapped_files, notes, parts, AUXV, FILES, PRPSINFO, PRSTATUS, REGISTERS_AT, SIGINFO, X64_ORDER,
};
use crate::minidump::ARM64_NAMES;
use crate::model::{Processor, Report};
use crate::source::Fields;

const PAGE: u64 = 4_096;
/// Facts about the start of a program that debuggers need to find its parts in memory.
const STARTS: [u64; 9] = [3, 4, 5, 6, 7, 8, 9, 0, 33];
/// Bytes that describe one library in the list that the system keeps for debuggers.
const LIBRARY: usize = 40;
const MOST_LIBRARIES: usize = 2_000;

fn note(into: &mut Vec<u8>, kind: u32, body: &[u8]) {
    for number in [5, body.len() as u32, kind] {
        into.extend_from_slice(&number.to_le_bytes());
    }
    into.extend_from_slice(b"CORE\0\0\0\0");
    into.extend_from_slice(body);
    into.resize(into.len().next_multiple_of(4), 0);
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    if let Some(place) = bytes.get_mut(at..at + value.len()) {
        place.copy_from_slice(value);
    }
}

fn thread(
    processor: Processor,
    body: &[u8],
    thread: &crate::model::Thread,
    sieve: &Sieve,
) -> Vec<u8> {
    let mut copy = vec![0; body.len()];
    // WHY: the signal and the number of the thread stand before the registers, times do not matter.
    for range in [0..14, 32..36] {
        if let Some(part) = body.get(range.clone()) {
            put(&mut copy, range.start, part);
        }
    }
    let names: &[&str] = if processor == Processor::Arm64 {
        &ARM64_NAMES
    } else {
        &X64_ORDER
    };
    for (name, value) in sieve.registers(&thread.registers) {
        if let Some(at) = names.iter().position(|known| *known == name) {
            put(&mut copy, REGISTERS_AT + at * 8, &value.to_le_bytes());
        }
    }
    if processor == Processor::X86_64 {
        for at in [17, 20] {
            let at = REGISTERS_AT + at * 8;
            if let Some(part) = body.get(at..at + 2) {
                put(&mut copy, at, part);
            }
        }
    }
    copy
}

fn files(body: &[u8], masker: &mut Masker) -> Vec<u8> {
    let mapped = mapped_files(body);
    let mut copy = (mapped.len() as u64).to_le_bytes().to_vec();
    copy.extend_from_slice(body.get(8..16).unwrap_or(&[0; 8]));
    for file in &mapped {
        for number in [file.start, file.end, file.page] {
            copy.extend_from_slice(&number.to_le_bytes());
        }
    }
    for file in &mapped {
        copy.extend_from_slice(masker.text(&file.path).as_bytes());
        copy.push(0);
    }
    copy
}

struct Block {
    address: u64,
    flags: u32,
    bytes: Vec<u8>,
}

/// The start of a program with nothing but its list of parts and the name of the build.
fn first_page(report: &Report<'_>, base: u64) -> Option<Vec<u8>> {
    let page = report.memory.read(base, PAGE as usize).ok()?;
    if !page.starts_with(b"\x7fELF") {
        return None;
    }
    let mut copy = vec![0; page.len()];
    put(&mut copy, 0, page.get(..64)?);
    let fields = Fields(&page);
    let at = usize::try_from(fields.u64(32)?).ok()?;
    let size = usize::from(fields.u16(56)?) * 56;
    put(&mut copy, at, page.get(at..at.checked_add(size)?)?);
    let parts = parts(&page, |at, size| report.memory.read(base + at, size)).ok()?;
    for part in parts.iter().filter(|part| part.kind == 4) {
        let start = usize::try_from(part.offset).ok()?;
        let Some(body) = page.get(start..start.checked_add(usize::try_from(part.in_file).ok()?)?)
        else {
            continue;
        };
        for note in notes(body) {
            if note.kind == 3 && note.name.starts_with(b"GNU") {
                let inside = note.body.as_ptr() as usize - page.as_ptr() as usize;
                put(&mut copy, inside - 16, page.get(inside - 16..inside)?);
                put(&mut copy, inside, note.body);
            }
        }
    }
    Some(copy)
}

/// The list of libraries that debuggers read, with masked paths. Without it they would not know
/// which library stands where.
fn libraries(report: &Report<'_>, starts: &[(u64, u64)], masker: &mut Masker) -> Vec<Block> {
    let word = |address: u64| report.memory.word(address, 8);
    let start = |kind: u64| {
        starts
            .iter()
            .find(|(known, _)| *known == kind)
            .map(|(_, at)| *at)
    };
    let mut blocks = Vec::new();
    let mut find = || -> Option<()> {
        let (table, count) = (start(3)?, start(5)?.min(200));
        let part = |at: u64, kind: u32| {
            let head = report.memory.read(table + at * 56, 56).ok()?;
            let fields = Fields(&head);
            (fields.u32(0)? == kind).then_some((fields.u64(16)?, fields.u64(40)?))
        };
        let moved = (0..count)
            .find_map(|at| part(at, 6))
            .map_or(0, |(at, _)| table.wrapping_sub(at));
        let (dynamic, size) = (0..count).find_map(|at| part(at, 2))?;
        let dynamic = dynamic.wrapping_add(moved);
        blocks.push(Block {
            address: dynamic,
            flags: 6,
            bytes: report
                .memory
                .read(dynamic, usize::try_from(size).ok()?.min(65_536))
                .ok()?,
        });
        let debug = (0..size / 16)
            .map(|at| dynamic + at * 16)
            .find(|at| word(*at) == Some(21))
            .and_then(|at| word(at + 8))?;
        blocks.push(Block {
            address: debug,
            flags: 6,
            bytes: report.memory.read(debug, 40).ok()?,
        });
        let mut library = word(debug + 8)?;
        for _ in 0..MOST_LIBRARIES {
            if library == 0 {
                break;
            }
            let mut entry = report.memory.read(library, LIBRARY).ok()?;
            let name_at = Fields(&entry).u64(8)?;
            let name = report.memory.read(name_at, PAGE as usize).ok()?;
            let old = Fields(&name).text(0)?;
            let name = masker.text(&old);
            if name.len() <= old.len() {
                let mut bytes = name.into_bytes();
                bytes.resize(old.len() + 1, 0);
                blocks.push(Block {
                    address: name_at,
                    flags: 6,
                    bytes,
                });
            } else {
                entry.get_mut(8..16)?.fill(0);
            }
            let next = Fields(&entry).u64(24)?;
            blocks.push(Block {
                address: library,
                flags: 6,
                bytes: entry,
            });
            library = next;
        }
        Some(())
    };
    let _ = find();
    blocks
}

/// Puts blocks that lie inside another into it, since no two parts of a core file may overlap.
fn joined(mut blocks: Vec<Block>) -> Vec<Block> {
    blocks.sort_by_key(|block| (block.address, std::cmp::Reverse(block.bytes.len())));
    let mut joined: Vec<Block> = Vec::new();
    for block in blocks {
        let inside = joined
            .last_mut()
            .filter(|last| block.address < last.address + last.bytes.len() as u64);
        if let Some(last) = inside {
            let at = usize::try_from(block.address - last.address).unwrap_or(usize::MAX);
            let end = at.saturating_add(block.bytes.len());
            if end > last.bytes.len() {
                last.bytes.resize(end, 0);
            }
            put(&mut last.bytes, at, &block.bytes);
            last.flags |= block.flags;
        } else {
            joined.push(block);
        }
    }
    joined
}

pub fn copy(report: &Report<'_>, sieve: &Sieve, masker: &mut Masker) -> PackResult<Copy> {
    let source = &report.memory.source;
    let header = source.read(0, 64)?;
    let mut kept = Vec::new();
    let mut threads = report.threads.iter();
    let mut starts = Vec::new();
    for part in parts(&header, |at, size| source.read(at, size))? {
        if part.kind != 4 {
            continue;
        }
        let bytes = source.read(
            part.offset,
            usize::try_from(part.in_file).unwrap_or(0).min(64 << 20),
        )?;
        for given in notes(&bytes) {
            let body = Fields(given.body);
            match given.kind {
                PRSTATUS => {
                    if let Some(about) = threads.next() {
                        let copy = thread(report.processor, given.body, about, sieve);
                        note(&mut kept, PRSTATUS, &copy);
                    }
                }
                PRPSINFO => {
                    let mut copy = vec![0; given.body.len()];
                    let name = body.from(40).text(0).unwrap_or_default();
                    let name = masker.text(name.get(..15).unwrap_or(&name));
                    let shown: Vec<u8> = name.bytes().take(15).collect();
                    put(&mut copy, 40, &shown);
                    put(&mut copy, 56, &shown);
                    note(&mut kept, PRPSINFO, &copy);
                }
                SIGINFO => {
                    let mut copy = vec![0; given.body.len()];
                    put(&mut copy, 0, given.body.get(..12).unwrap_or_default());
                    let address = report.reason.address.map_or(0, |at| sieve.address(at));
                    put(&mut copy, 16, &address.to_le_bytes());
                    note(&mut kept, SIGINFO, &copy);
                }
                AUXV => {
                    let mut copy = Vec::new();
                    for pair in given.body.as_chunks::<16>().0 {
                        let fields = Fields(pair);
                        let kind = fields.u64(0).unwrap_or(0);
                        if STARTS.contains(&kind) {
                            copy.extend_from_slice(pair);
                            starts.push((kind, fields.u64(8).unwrap_or(0)));
                        }
                    }
                    note(&mut kept, AUXV, &copy);
                }
                FILES => {
                    let copy = files(given.body, masker);
                    note(&mut kept, FILES, &copy);
                }
                _ => {}
            }
        }
    }
    let mut blocks = Vec::new();
    for module in &report.modules {
        if let Some(bytes) = first_page(report, module.base) {
            blocks.push(Block {
                address: module.base,
                flags: 4,
                bytes,
            });
        }
    }
    let mut stacks = std::collections::BTreeMap::<u64, u64>::new();
    for stack in report
        .threads
        .iter()
        .filter_map(|thread| report.stack_of(thread))
    {
        let start = stacks.entry(stack.end).or_insert(stack.start);
        *start = stack.start.min(*start);
    }
    for (end, start) in stacks {
        let start = start / 8 * 8;
        let mut bytes = report
            .memory
            .read(start, usize::try_from(end - start).unwrap_or(0))?;
        sieve.stack(&mut bytes, 8);
        blocks.push(Block {
            address: start,
            flags: 6,
            bytes,
        });
    }
    blocks.extend(libraries(report, &starts, masker));
    let blocks = joined(blocks);
    Ok(Copy {
        bytes: write(&header, &kept, &blocks),
        kept: vec!["threads", "stacks", "places in code", "libraries", "reason"],
        removed: vec![
            "contents of memory",
            "arguments and environment",
            "values in registers",
            "vector registers",
        ],
    })
}

fn write(header: &[u8], notes: &[u8], blocks: &[Block]) -> Vec<u8> {
    let count = blocks.len() + 1;
    let start = 64 + count * 56;
    let mut bytes = header.get(..64).unwrap_or_default().to_vec();
    bytes.resize(64, 0);
    put(&mut bytes, 32, &64_u64.to_le_bytes());
    put(&mut bytes, 40, &[0; 8]);
    put(&mut bytes, 56, &(count as u16).to_le_bytes());
    put(&mut bytes, 58, &[0; 6]);
    let mut at = start as u64;
    let mut part = |kind: u32, flags: u32, address: u64, size: usize, align: u64| {
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&flags.to_le_bytes());
        let in_memory = if kind == 4 { 0 } else { size as u64 };
        for number in [at, address, 0, size as u64, in_memory, align] {
            bytes.extend_from_slice(&number.to_le_bytes());
        }
        at += (size as u64).next_multiple_of(8);
    };
    part(4, 0, 0, notes.len(), 4);
    for block in blocks {
        part(1, block.flags, block.address, block.bytes.len(), 1);
    }
    for content in std::iter::once(notes).chain(blocks.iter().map(|block| block.bytes.as_slice())) {
        bytes.extend_from_slice(content);
        bytes.resize(bytes.len().next_multiple_of(8), 0);
    }
    bytes
}
