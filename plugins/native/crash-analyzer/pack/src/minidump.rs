//! Reads minidumps, as Windows, Crashpad, Breakpad and Electron write them.

use lattice_pack_sdk::{PackError, PackResult};

use crate::model::{
    Memory, Module, Processor, Reason, Registers, Report, Segment, System, Thread, MOST_MODULES,
    MOST_THREADS,
};
use crate::reason;
use crate::source::{hex, Fields, Source};

pub const X64: [(&str, usize); 17] = [
    ("rax", 120),
    ("rcx", 128),
    ("rdx", 136),
    ("rbx", 144),
    ("rsp", 152),
    ("rbp", 160),
    ("rsi", 168),
    ("rdi", 176),
    ("r8", 184),
    ("r9", 192),
    ("r10", 200),
    ("r11", 208),
    ("r12", 216),
    ("r13", 224),
    ("r14", 232),
    ("r15", 240),
    ("rip", 248),
];
pub const X86: [(&str, usize); 9] = [
    ("edi", 156),
    ("esi", 160),
    ("ebx", 164),
    ("edx", 168),
    ("ecx", 172),
    ("eax", 176),
    ("ebp", 180),
    ("eip", 184),
    ("esp", 196),
];
pub const ARM64_NAMES: [&str; 33] = [
    "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14",
    "x15", "x16", "x17", "x18", "x19", "x20", "x21", "x22", "x23", "x24", "x25", "x26", "x27",
    "x28", "x29", "x30", "sp", "pc",
];
const ARM_NAMES: [&str; 16] = [
    "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp", "lr",
    "pc",
];
const LONGEST_STREAM: usize = 64 << 20;

/// Offsets of the registers in the context record of this processor.
pub fn layout(processor: Processor) -> Vec<(&'static str, usize)> {
    match processor {
        Processor::X86_64 => X64.to_vec(),
        Processor::X86 => X86.to_vec(),
        Processor::Arm64 => (0..)
            .zip(ARM64_NAMES)
            .map(|(at, name)| (name, 8 + at * 8))
            .collect(),
        Processor::Arm => (0..)
            .zip(ARM_NAMES)
            .map(|(at, name)| (name, 4 + at * 4))
            .collect(),
        Processor::Unknown => Vec::new(),
    }
}

fn registers(processor: Processor, context: &[u8]) -> Registers {
    let fields = Fields(context);
    let wide = processor.word() == 8;
    Registers(
        layout(processor)
            .into_iter()
            .filter_map(|(name, at)| {
                let value = if wide {
                    fields.u64(at)?
                } else {
                    u64::from(fields.u32(at)?)
                };
                Some((name, value))
            })
            .collect(),
    )
}

fn broken(what: &str) -> PackError {
    PackError::invalid(format!("the minidump is damaged: {what}")).at("/crash")
}

fn utf16(source: &Source<'_>, at: u32) -> PackResult<String> {
    let length = Fields(&source.read(u64::from(at), 4)?)
        .u32(0)
        .unwrap_or(0)
        .min(65_536);
    let bytes = source.read(u64::from(at) + 4, length as usize)?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    Ok(String::from_utf16_lossy(&units))
}

/// Every way in which a symbol file may write the name of this build.
fn build_ids(record: &[u8]) -> (Vec<String>, Option<String>) {
    let fields = Fields(record);
    match record.get(..4) {
        Some(b"RSDS") => {
            let raw = record.get(4..20).unwrap_or_default();
            let guid = match (
                fields.u32(4),
                fields.u16(8),
                fields.u16(10),
                record.get(12..20),
            ) {
                (Some(a), Some(b), Some(c), Some(rest)) => {
                    format!("{a:08x}{b:04x}{c:04x}{}", hex(rest))
                }
                _ => String::new(),
            };
            let file = fields.text(24).filter(|file| !file.is_empty());
            (vec![guid, hex(raw)], file)
        }
        Some(b"LEpB") => {
            let id = record.get(4..).unwrap_or_default();
            let mut ids = vec![hex(id)];
            if let Some(start) = id.get(..16).filter(|start| start.len() < id.len()) {
                ids.push(hex(start));
            }
            (ids, None)
        }
        _ => (Vec::new(), None),
    }
}

struct Stream {
    kind: u32,
    at: u64,
    bytes: Vec<u8>,
}

fn streams(source: &Source<'_>) -> PackResult<Vec<Stream>> {
    let header = source.read(0, 32)?;
    let fields = Fields(&header);
    let count = fields
        .u32(8)
        .ok_or_else(|| broken("its start is missing"))?
        .min(1_000);
    let start = fields
        .u32(12)
        .ok_or_else(|| broken("its start is missing"))?;
    let list = source.read(u64::from(start), count as usize * 12)?;
    let mut streams = Vec::new();
    for entry in list.as_chunks::<12>().0 {
        let entry = Fields(entry);
        let (Some(kind), Some(size), Some(at)) = (entry.u32(0), entry.u32(4), entry.u32(8)) else {
            continue;
        };
        if matches!(kind, 3 | 4 | 5 | 6 | 7 | 9 | 24) {
            streams.push(Stream {
                kind,
                at: u64::from(at),
                bytes: source.read(u64::from(at), (size as usize).min(LONGEST_STREAM))?,
            });
        }
    }
    Ok(streams)
}

/// Records after a number of them. Some writers leave four bytes between.
fn records(bytes: &[u8], size: usize, most: usize) -> impl Iterator<Item = Fields<'_>> {
    let count = Fields(bytes).u32(0).unwrap_or(0) as usize;
    let start = if bytes.len() >= 8 + count.saturating_mul(size) {
        8
    } else {
        4
    };
    bytes
        .get(start..)
        .unwrap_or_default()
        .chunks_exact(size)
        .take(count.min(most))
        .map(Fields)
}

fn modules(source: &Source<'_>, bytes: &[u8]) -> PackResult<Vec<Module>> {
    let mut modules = Vec::new();
    for record in records(bytes, 108, MOST_MODULES) {
        let (Some(base), Some(size), Some(name)) = (record.u64(0), record.u32(8), record.u32(20))
        else {
            continue;
        };
        let (length, at) = (record.u32(76).unwrap_or(0), record.u32(80).unwrap_or(0));
        let build = source.read(u64::from(at), length.min(4_096) as usize)?;
        let (mut ids, debug_file) = build_ids(&build);
        if let Some(time) = record.u32(16).filter(|time| *time != 0) {
            ids.push(format!("{time:08x}{size:x}"));
        }
        modules.push(Module {
            path: utf16(source, name)?,
            base,
            size: u64::from(size),
            ids,
            debug_file,
        });
    }
    Ok(modules)
}

fn memory(streams: &[Stream]) -> Vec<Segment> {
    let mut segments = Vec::new();
    for stream in streams {
        if stream.kind == 5 {
            for record in records(&stream.bytes, 16, usize::MAX) {
                if let (Some(address), Some(size), Some(at)) =
                    (record.u64(0), record.u32(8), record.u32(12))
                {
                    segments.push(Segment {
                        address,
                        size: u64::from(size),
                        offset: u64::from(at),
                    });
                }
            }
        }
        if stream.kind == 9 {
            let fields = Fields(&stream.bytes);
            let mut offset = fields.u64(8).unwrap_or(stream.at);
            for record in stream
                .bytes
                .get(16..)
                .unwrap_or_default()
                .as_chunks::<16>()
                .0
            {
                let record = Fields(record);
                if let (Some(address), Some(size)) = (record.u64(0), record.u64(8)) {
                    segments.push(Segment {
                        address,
                        size,
                        offset,
                    });
                    offset = offset.saturating_add(size);
                }
            }
        }
    }
    segments
}

struct Exception {
    thread: u64,
    reason: Reason,
    context: Option<Registers>,
}

fn exception(
    source: &Source<'_>,
    bytes: &[u8],
    system: System,
    processor: Processor,
) -> PackResult<Option<Exception>> {
    let fields = Fields(bytes);
    let (Some(thread), Some(code), Some(flags), Some(at)) =
        (fields.u32(0), fields.u32(8), fields.u32(12), fields.u64(24))
    else {
        return Ok(None);
    };
    let count = fields.u32(32).unwrap_or(0).min(15) as usize;
    let details: Vec<u64> = (0..count).filter_map(|i| fields.u64(40 + i * 8)).collect();
    let reason = match system {
        System::Windows | System::Unknown => reason::windows(code, &details, at),
        System::Macos | System::Ios => reason::apple(
            code,
            details.first().copied().unwrap_or(0).max(u64::from(flags)),
            at,
        ),
        System::Linux | System::Android => reason::signal(
            code.cast_signed(),
            // WHY: writers that know no code leave zero, which would read as sent by a program.
            if flags == 0 { 1 } else { flags.cast_signed() },
            Some(at),
            system,
        ),
    };
    let (size, place) = (fields.u32(160).unwrap_or(0), fields.u32(164).unwrap_or(0));
    let context = source.read(u64::from(place), size.min(16_384) as usize)?;
    Ok(Some(Exception {
        thread: u64::from(thread),
        reason,
        context: (size > 0).then(|| registers(processor, &context)),
    }))
}

pub fn read(source: Source<'_>) -> PackResult<Report<'_>> {
    let streams = streams(&source)?;
    let stream = |kind: u32| {
        streams
            .iter()
            .find(|stream| stream.kind == kind)
            .map(|stream| stream.bytes.as_slice())
    };
    let about = Fields(stream(7).ok_or_else(|| broken("nothing says which computer it is from"))?);
    let processor = match about.u16(0) {
        Some(0) => Processor::X86,
        Some(5) => Processor::Arm,
        Some(9) => Processor::X86_64,
        Some(12 | 0x8003) => Processor::Arm64,
        _ => Processor::Unknown,
    };
    let system = match about.u32(20) {
        Some(1..=3) => System::Windows,
        Some(0x8101) => System::Macos,
        Some(0x8102) => System::Ios,
        Some(0x8201) => System::Linux,
        Some(0x8203) => System::Android,
        _ => System::Unknown,
    };
    let mut names = Vec::new();
    for record in stream(24)
        .and_then(|bytes| bytes.get(4..))
        .unwrap_or_default()
        .as_chunks::<12>()
        .0
        .iter()
        .take(MOST_THREADS)
    {
        let record = Fields(record);
        if let (Some(thread), Some(at)) = (record.u32(0), record.u64(4)) {
            names.push((
                u64::from(thread),
                utf16(&source, u32::try_from(at).unwrap_or(u32::MAX))?,
            ));
        }
    }
    let mut segments = memory(&streams);
    let mut threads = Vec::new();
    for record in records(stream(3).unwrap_or_default(), 48, MOST_THREADS) {
        let id = u64::from(record.u32(0).unwrap_or(0));
        let (size, at) = (record.u32(40).unwrap_or(0), record.u32(44).unwrap_or(0));
        let context = source.read(u64::from(at), size.min(16_384) as usize)?;
        if let (Some(address), Some(size), Some(at)) =
            (record.u64(24), record.u32(32), record.u32(36))
        {
            if !segments.iter().any(|segment| segment.address == address) {
                segments.push(Segment {
                    address,
                    size: u64::from(size),
                    offset: u64::from(at),
                });
            }
        }
        threads.push(Thread {
            id,
            name: names
                .iter()
                .find(|(thread, _)| *thread == id)
                .map(|(_, name)| name.clone()),
            registers: registers(processor, &context),
            listed: Vec::new(),
        });
    }
    if threads.is_empty() {
        return Err(broken("it lists no threads"));
    }
    let modules = modules(&source, stream(4).unwrap_or_default())?;
    let mut crashed = 0;
    let mut reason = Reason {
        kind: "no crash".to_owned(),
        meaning: "someone took this picture of a running program".to_owned(),
        ..Reason::default()
    };
    if let Some(bytes) = stream(6) {
        if let Some(exception) = exception(&source, bytes, system, processor)? {
            crashed = threads
                .iter()
                .position(|thread| thread.id == exception.thread)
                .unwrap_or(0);
            reason = exception.reason;
            if let (Some(thread), Some(context)) = (threads.get_mut(crashed), exception.context) {
                thread.registers = context;
            }
        }
    }
    let version = match (about.u32(8), about.u32(12), about.u32(16)) {
        (Some(major), Some(minor), Some(build)) => Some(format!("{major}.{minor}.{build}")),
        _ => None,
    };
    Ok(Report {
        format: "minidump",
        system,
        processor,
        system_version: version,
        program: modules.first().map(|module| module.name().to_owned()),
        modules,
        threads,
        crashed,
        reason,
        memory: Memory::new(source, segments),
    })
}
