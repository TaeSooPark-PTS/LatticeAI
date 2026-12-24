//! Reads the core files that Linux writes for 64-bit programs.

use lattice_pack_sdk::{PackError, PackResult};

use crate::minidump::ARM64_NAMES;
use crate::model::{
    base_name, Memory, Module, Processor, Reason, Registers, Report, Segment, System, Thread,
    MOST_MODULES, MOST_THREADS,
};
use crate::reason;
use crate::source::{hex, Fields, Source};

pub const PRSTATUS: u32 = 1;
pub const PRPSINFO: u32 = 3;
pub const AUXV: u32 = 6;
pub const SIGINFO: u32 = 0x5349_4749;
pub const FILES: u32 = 0x4649_4c45;
/// Where the registers stand in a note about a thread.
pub const REGISTERS_AT: usize = 112;
pub const X64_ORDER: [&str; 21] = [
    "r15", "r14", "r13", "r12", "rbp", "rbx", "r11", "r10", "r9", "r8", "rax", "rcx", "rdx", "rsi",
    "rdi", "orig_rax", "rip", "cs", "eflags", "rsp", "ss",
];
const LARGEST_NOTES: usize = 64 << 20;
const PAGE: u64 = 4_096;

pub struct Part {
    pub kind: u32,
    pub flags: u32,
    pub offset: u64,
    pub address: u64,
    pub in_file: u64,
    pub in_memory: u64,
}

fn broken(what: &str) -> PackError {
    PackError::invalid(format!("the core file is damaged: {what}")).at("/crash")
}

/// Program headers of an ELF file whose bytes `read` gives.
pub fn parts(
    header: &[u8],
    read: impl Fn(u64, usize) -> PackResult<Vec<u8>>,
) -> PackResult<Vec<Part>> {
    let fields = Fields(header);
    let (Some(at), Some(size), Some(count)) = (fields.u64(32), fields.u16(54), fields.u16(56))
    else {
        return Err(broken("its start is missing"));
    };
    if size != 56 {
        return Err(broken("its list of parts has an unknown shape"));
    }
    let mut count = usize::from(count);
    if count == 0xffff {
        // WHY: with more parts than fit here, the first section header holds the count.
        let first = read(fields.u64(40).unwrap_or(0), 64)?;
        count = Fields(&first).u32(44).unwrap_or(0).min(1 << 20) as usize;
    }
    Ok(read(at, count * 56)?
        .as_chunks::<56>()
        .0
        .iter()
        .filter_map(|part| {
            let part = Fields(part);
            Some(Part {
                kind: part.u32(0)?,
                flags: part.u32(4)?,
                offset: part.u64(8)?,
                address: part.u64(16)?,
                in_file: part.u64(32)?,
                in_memory: part.u64(40)?,
            })
        })
        .collect())
}

pub struct Note<'n> {
    pub name: &'n [u8],
    pub kind: u32,
    pub body: &'n [u8],
}

pub fn notes(bytes: &[u8]) -> Vec<Note<'_>> {
    let mut notes = Vec::new();
    let mut at = 0;
    let fields = Fields(bytes);
    while let (Some(name), Some(size), Some(kind)) =
        (fields.u32(at), fields.u32(at + 4), fields.u32(at + 8))
    {
        let name_at = at + 12;
        let body_at = name_at + (name as usize).next_multiple_of(4);
        let end = body_at.saturating_add(size as usize);
        let (Some(name), Some(body)) = (
            bytes.get(name_at..name_at + name as usize),
            bytes.get(body_at..end),
        ) else {
            break;
        };
        notes.push(Note { name, kind, body });
        at = end.next_multiple_of(4);
    }
    notes
}

pub struct Mapped {
    pub start: u64,
    pub end: u64,
    pub page: u64,
    pub path: String,
}

pub fn mapped_files(body: &[u8]) -> Vec<Mapped> {
    let fields = Fields(body);
    let count = fields.u64(0).unwrap_or(0).min(1 << 20) as usize;
    let names = body.get(16 + count * 24..).unwrap_or_default();
    (0..count)
        .zip(names.split(|byte| *byte == 0))
        .filter_map(|(at, name)| {
            let at = 16 + at * 24;
            Some(Mapped {
                start: fields.u64(at)?,
                end: fields.u64(at + 8)?,
                page: fields.u64(at + 16)?,
                path: String::from_utf8_lossy(name).into_owned(),
            })
        })
        .collect()
}

fn registers(processor: Processor, body: &[u8]) -> Registers {
    let fields = Fields(body).from(REGISTERS_AT);
    let names: &[&'static str] = if processor == Processor::Arm64 {
        &ARM64_NAMES
    } else {
        &X64_ORDER
    };
    Registers(
        (0..)
            .zip(names)
            .filter(|(_, name)| !matches!(**name, "orig_rax" | "cs" | "eflags" | "ss"))
            .filter_map(|(at, name)| Some((*name, fields.u64(at * 8)?)))
            .collect(),
    )
}

/// The name that the linker gave a build, from the copy of the program's start in memory.
fn build_id(memory: &Memory<'_>, base: u64) -> Option<Vec<String>> {
    let header = memory.read(base, 64).ok()?;
    if header.get(..4)? != b"\x7fELF" {
        return None;
    }
    let parts = parts(&header, |at, size| memory.read(base + at, size)).ok()?;
    let first = parts
        .iter()
        .filter(|part| part.kind == 1)
        .map(|part| part.address)
        .min()
        .unwrap_or(0)
        / PAGE
        * PAGE;
    for part in parts.iter().filter(|part| part.kind == 4) {
        let size = usize::try_from(part.in_file).ok()?.min(65_536);
        let bytes = memory
            .read(base.checked_add(part.address.checked_sub(first)?)?, size)
            .ok()?;
        if let Some(note) = notes(&bytes)
            .into_iter()
            .find(|note| note.kind == 3 && note.name.starts_with(b"GNU"))
        {
            return Some(ids_of(note.body));
        }
    }
    None
}

pub fn ids_of(build_id: &[u8]) -> Vec<String> {
    let mut ids = vec![hex(build_id)];
    if let Some(start) = build_id.get(..16).filter(|_| build_id.len() > 16) {
        ids.push(hex(start));
    }
    ids
}

fn modules(files: &[Mapped]) -> Vec<Module> {
    let mut modules: Vec<Module> = Vec::new();
    for file in files {
        let path = file.path.strip_suffix(" (deleted)").unwrap_or(&file.path);
        let same = modules.last_mut().filter(|module| module.path == path);
        if let Some(module) = same {
            module.size = file.end.saturating_sub(module.base);
        } else if modules.len() < MOST_MODULES {
            modules.push(Module {
                path: path.to_owned(),
                base: file.start,
                size: file.end.saturating_sub(file.start),
                ..Module::default()
            });
        }
    }
    modules
}

pub fn read(source: Source<'_>) -> PackResult<Report<'_>> {
    let header = source.read(0, 64)?;
    let fields = Fields(&header);
    if (fields.u8(4), fields.u8(5)) != (Some(2), Some(1)) {
        return Err(
            PackError::unsupported("only core files of 64-bit programs can be read").at("/crash"),
        );
    }
    let processor = match fields.u16(18) {
        Some(62) => Processor::X86_64,
        Some(183) => Processor::Arm64,
        _ => {
            return Err(PackError::unsupported(
                "only core files of x86-64 and arm64 programs can be read",
            )
            .at("/crash"))
        }
    };
    let parts = parts(&header, |at, size| source.read(at, size))?;
    let mut threads = Vec::new();
    let mut reason = Reason::default();
    let mut program = None;
    let mut modules_found = Vec::new();
    let mut signal = 0;
    let mut list_at = None;
    for part in parts.iter().filter(|part| part.kind == 4) {
        let size = usize::try_from(part.in_file)
            .unwrap_or(usize::MAX)
            .min(LARGEST_NOTES);
        let bytes = source.read(part.offset, size)?;
        for note in notes(&bytes) {
            let body = Fields(note.body);
            match note.kind {
                PRSTATUS if threads.len() < MOST_THREADS => {
                    if threads.is_empty() {
                        signal = i32::from(body.u16(12).unwrap_or(0));
                    }
                    threads.push(Thread {
                        id: u64::from(body.u32(32).unwrap_or(0)),
                        registers: registers(processor, note.body),
                        ..Thread::default()
                    });
                }
                PRPSINFO => {
                    program = note.body.get(40..56).and_then(|name| Fields(name).text(0));
                }
                SIGINFO => {
                    reason = reason::signal(
                        body.i32(0).unwrap_or(0),
                        body.i32(8).unwrap_or(0),
                        body.u64(16),
                        System::Linux,
                    );
                }
                AUXV => {
                    list_at = note
                        .body
                        .as_chunks::<16>()
                        .0
                        .iter()
                        .map(|entry| Fields(entry))
                        .find(|pair| pair.u64(0) == Some(3))
                        .and_then(|pair| pair.u64(8));
                }
                FILES => modules_found = modules(&mapped_files(note.body)),
                _ => {}
            }
        }
    }
    if threads.is_empty() {
        return Err(broken("it lists no threads"));
    }
    if reason.kind.is_empty() {
        reason = reason::signal(signal, 0, None, System::Linux);
    }
    let segments = parts
        .iter()
        .filter(|part| part.kind == 1)
        .map(|part| Segment {
            address: part.address,
            size: part.in_file,
            offset: part.offset,
        })
        .collect();
    let code = parts
        .iter()
        .filter(|part| part.kind == 1 && part.flags & 1 != 0)
        .map(|part| part.address..part.address.saturating_add(part.in_memory))
        .collect();
    let memory = Memory::new(source, segments).with_code(code);
    if modules_found.is_empty() {
        let name = program.as_deref().unwrap_or("program");
        modules_found.extend(list_at.and_then(|at| found_by_start(&memory, at, name)));
    }
    for module in &mut modules_found {
        module.ids = build_id(&memory, module.base).unwrap_or_default();
    }
    modules_found.retain(|module| {
        !module.ids.is_empty() || is_program(&memory, module.base) || is_code(&module.path)
    });
    Ok(Report {
        format: "core",
        system: System::Linux,
        processor,
        system_version: None,
        program,
        modules: modules_found,
        threads,
        crashed: 0,
        reason,
        memory,
    })
}

fn is_program(memory: &Memory<'_>, base: u64) -> bool {
    memory.read(base, 4).is_ok_and(|start| start == b"\x7fELF")
}

/// The program itself, found by its own start in memory. Some writers of core files leave out the
/// list of files.
fn found_by_start(memory: &Memory<'_>, list: u64, name: &str) -> Option<Module> {
    let base = list / PAGE * PAGE;
    let header = memory.read(base, 64).ok()?;
    if !header.starts_with(b"\x7fELF") {
        return None;
    }
    let parts = parts(&header, |at, size| memory.read(base + at, size)).ok()?;
    let loaded = || parts.iter().filter(|part| part.kind == 1);
    let first = loaded().map(|part| part.address).min()? / PAGE * PAGE;
    let end = loaded()
        .map(|part| part.address.saturating_add(part.in_memory))
        .max()?;
    Some(Module {
        path: name.to_owned(),
        base,
        size: end.saturating_sub(first),
        ..Module::default()
    })
}

/// Whether a mapped file is a library by its name. Data files are mapped too.
fn is_code(path: &str) -> bool {
    let name = base_name(path);
    name.contains(".so") || !name.contains('.')
}
