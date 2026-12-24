//! Writes minidumps.

use std::collections::BTreeMap;

use lattice_pack_sdk::PackResult;
use pack_mask::Masker;

use super::{Copy, Sieve};
use crate::minidump::layout;
use crate::model::{Processor, Registers, Report};
use crate::source::Fields;

struct Writer(Vec<u8>);

impl Writer {
    fn put(&mut self, bytes: &[u8]) -> (u32, u32) {
        self.0.resize(self.0.len().next_multiple_of(8), 0);
        let at = u32::try_from(self.0.len()).unwrap_or(u32::MAX);
        self.0.extend_from_slice(bytes);
        (u32::try_from(bytes.len()).unwrap_or(u32::MAX), at)
    }

    fn name(&mut self, text: &str) -> u32 {
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut bytes = (units.len() as u32).to_le_bytes().to_vec();
        bytes.extend(units);
        bytes.extend([0, 0]);
        self.put(&bytes).1
    }
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A context with the kind of its content and the places in code and stacks, and zeros else.
fn context(processor: Processor, old: &[u8], registers: &Registers, sieve: &Sieve) -> Vec<u8> {
    let mut copy = vec![0; old.len()];
    let flags = if processor == Processor::X86_64 {
        48
    } else {
        0
    };
    let mut put = |at: usize, value: &[u8]| {
        if let Some(place) = copy.get_mut(at..at + value.len()) {
            place.copy_from_slice(value);
        }
    };
    if let Some(kind) = old.get(flags..flags + 4) {
        put(flags, kind);
    }
    let places = layout(processor);
    for (name, value) in sieve.registers(registers) {
        if let Some((_, at)) = places.iter().find(|(known, _)| *known == name) {
            let bytes = value.to_le_bytes();
            put(*at, &bytes[..processor.word()]);
        }
    }
    copy
}

/// The part that names the build, with the path of the symbol file masked.
fn build(old: &[u8], masker: &mut Masker) -> Vec<u8> {
    match old.get(..4) {
        Some(b"RSDS") => {
            let mut copy = old.get(..24).unwrap_or_default().to_vec();
            let file = Fields(old).text(24).unwrap_or_default();
            copy.extend(masker.text(&file).into_bytes());
            copy.push(0);
            copy
        }
        Some(b"LEpB") => old.to_vec(),
        _ => Vec::new(),
    }
}

pub fn copy(report: &Report<'_>, sieve: &Sieve, masker: &mut Masker) -> PackResult<Copy> {
    let source = &report.memory.source;
    let header = source.read(0, 32)?;
    let fields = Fields(&header);
    let count = fields.u32(8).unwrap_or(0).min(1_000) as usize;
    let list = source.read(u64::from(fields.u32(12).unwrap_or(0)), count * 12)?;
    let stream = |wanted: u32| -> PackResult<Vec<u8>> {
        for entry in list.as_chunks::<12>().0.iter().map(|entry| Fields(entry)) {
            if entry.u32(0) == Some(wanted) {
                let size = entry.u32(4).unwrap_or(0).min(64 << 20) as usize;
                return source.read(u64::from(entry.u32(8).unwrap_or(0)), size);
            }
        }
        Ok(Vec::new())
    };
    let mut writer = Writer(vec![0; 32 + 7 * 12]);
    let mut streams = Vec::new();

    let mut about = stream(7)?;
    about.resize(56, 0);
    let version = writer.name("");
    about[24..28].copy_from_slice(&version.to_le_bytes());
    streams.push((7, writer.put(&about)));

    let old_modules = stream(4)?;
    let mut modules = numbers(&[report.modules.len() as u32]);
    let padded = old_modules.len() >= 8 + report.modules.len() * 108;
    let records = old_modules
        .get(if padded { 8 } else { 4 }..)
        .unwrap_or_default()
        .as_chunks::<108>()
        .0
        .iter();
    for (module, old) in report.modules.iter().zip(records) {
        let mut record = old.to_vec();
        let name = writer.name(&masker.text(&module.path));
        let old = Fields(old);
        let (size, at) = (old.u32(76).unwrap_or(0), old.u32(80).unwrap_or(0));
        let id = source.read(u64::from(at), size.min(4_096) as usize)?;
        let (size, at) = writer.put(&build(&id, masker));
        record[20..24].copy_from_slice(&name.to_le_bytes());
        record[76..].fill(0);
        record[76..84].copy_from_slice(&numbers(&[size, at]));
        modules.extend(record);
    }
    streams.push((4, writer.put(&modules)));

    let word = report.processor.word();
    let mut stacks = BTreeMap::new();
    let mut threads = numbers(&[report.threads.len() as u32]);
    let mut contexts = BTreeMap::new();
    let old_threads = stream(3)?;
    let padded = old_threads.len() >= 8 + report.threads.len() * 48;
    let records = old_threads
        .get(if padded { 8 } else { 4 }..)
        .unwrap_or_default()
        .as_chunks::<48>()
        .0
        .iter();
    for (thread, old) in report.threads.iter().zip(records) {
        let mut stack = [0; 16];
        if let Some(range) = report.stack_of(thread) {
            let start = range.start / word as u64 * word as u64;
            let (size, at) = if let Some(known) = stacks.get(&start) {
                *known
            } else {
                let size = usize::try_from(range.end - start).unwrap_or(0);
                let mut bytes = report.memory.read(start, size)?;
                sieve.stack(&mut bytes, word);
                let place = writer.put(&bytes);
                stacks.insert(start, place);
                place
            };
            stack[..8].copy_from_slice(&start.to_le_bytes());
            stack[8..].copy_from_slice(&numbers(&[size, at]));
        }
        let old = Fields(old);
        let (size, at) = (old.u32(40).unwrap_or(0), old.u32(44).unwrap_or(0));
        let bytes = source.read(u64::from(at), size.min(16_384) as usize)?;
        let place = writer.put(&context(report.processor, &bytes, &thread.registers, sieve));
        contexts.insert(thread.id, place);
        threads.extend(numbers(&[
            u32::try_from(thread.id).unwrap_or(0),
            0,
            0,
            0,
            0,
            0,
        ]));
        threads.extend(stack);
        threads.extend(numbers(&[place.0, place.1]));
    }
    streams.push((3, writer.put(&threads)));

    let mut memory = numbers(&[stacks.len() as u32]);
    for (start, (size, at)) in &stacks {
        memory.extend(start.to_le_bytes());
        memory.extend(numbers(&[*size, *at]));
    }
    streams.push((5, writer.put(&memory)));

    let old = stream(6)?;
    if !old.is_empty() {
        let mut record = old.clone();
        record.resize(168, 0);
        for at in [16, 24].into_iter().chain((0..15).map(|at| 40 + at * 8)) {
            let value = Fields(&old).u64(at).unwrap_or(0);
            record[at..at + 8].copy_from_slice(&sieve.address(value).to_le_bytes());
        }
        let thread = u64::from(Fields(&old).u32(0).unwrap_or(0));
        let (size, at) = contexts.get(&thread).copied().unwrap_or_default();
        record[160..168].copy_from_slice(&numbers(&[size, at]));
        streams.push((6, writer.put(&record)));
    }

    let named: Vec<_> = report
        .threads
        .iter()
        .filter_map(|thread| Some((thread.id, thread.name.as_deref()?)))
        .collect();
    if !named.is_empty() {
        let mut names = numbers(&[named.len() as u32]);
        for (id, name) in named {
            let at = writer.name(&masker.text(name));
            names.extend(numbers(&[u32::try_from(id).unwrap_or(0), at, 0]));
        }
        streams.push((24, writer.put(&names)));
    }

    let mut bytes = writer.0;
    let mut start = header.get(..8).unwrap_or_default().to_vec();
    start.extend(numbers(&[streams.len() as u32, 32, 0]));
    start.extend(header.get(20..32).unwrap_or_default());
    start.resize(32, 0);
    for (kind, (size, at)) in streams {
        start.extend(numbers(&[kind, size, at]));
    }
    bytes[..start.len()].copy_from_slice(&start);
    Ok(Copy {
        bytes,
        kept: vec!["threads", "stacks", "places in code", "libraries", "reason"],
        removed: vec![
            "contents of memory",
            "arguments and environment",
            "values in registers",
            "vector registers",
            "notes of other programs",
        ],
    })
}
