//! What a crash report tells, whatever its format.

use std::collections::BTreeSet;
use std::ops::Range;

use lattice_pack_sdk::PackResult;

use crate::source::{Fields, Source};

pub const MOST_MODULES: usize = 8_192;
pub const MOST_THREADS: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Linux,
    Android,
    Windows,
    Macos,
    Ios,
    Unknown,
}

impl System {
    pub fn name(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Android => "android",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Ios => "ios",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Processor {
    X86,
    X86_64,
    Arm,
    Arm64,
    Unknown,
}

impl Processor {
    pub fn name(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X86_64 => "x86_64",
            Self::Arm => "arm",
            Self::Arm64 => "arm64",
            Self::Unknown => "unknown",
        }
    }

    pub fn word(self) -> usize {
        match self {
            Self::X86 | Self::Arm => 4,
            _ => 8,
        }
    }

    /// Names of the registers with the next instruction, the stack, the frame and, where there
    /// is one, the way back.
    pub fn roles(self) -> [&'static str; 4] {
        match self {
            Self::X86 => ["eip", "esp", "ebp", ""],
            Self::Arm => ["pc", "sp", "r11", "lr"],
            Self::Arm64 => ["pc", "sp", "x29", "x30"],
            _ => ["rip", "rsp", "rbp", ""],
        }
    }
}

/// A program or a library in the memory of the process.
#[derive(Debug, Clone, Default)]
pub struct Module {
    pub path: String,
    pub base: u64,
    pub size: u64,
    /// What the build is called in the ways that symbol files name it.
    pub ids: Vec<String>,
    /// The symbol file that the build named.
    pub debug_file: Option<String>,
}

impl Module {
    pub fn name(&self) -> &str {
        base_name(&self.path)
    }

    pub fn range(&self) -> Range<u64> {
        self.base..self.base.saturating_add(self.size)
    }
}

pub fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[derive(Debug, Clone, Default)]
pub struct Registers(pub Vec<(&'static str, u64)>);

impl Registers {
    pub fn get(&self, name: &str) -> Option<u64> {
        self.0
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, value)| *value)
    }
}

/// The names of people that stand in paths, such as `minji` in `/home/minji/shop`.
pub fn people<'p>(paths: impl Iterator<Item = &'p str>) -> BTreeSet<String> {
    let mut people = BTreeSet::new();
    for path in paths {
        let path = path.replace('\\', "/");
        for folder in ["/home/", "/Users/", "/Documents and Settings/"] {
            let name = path
                .split_once(folder)
                .and_then(|(_, rest)| rest.split_once('/'))
                .map(|(name, _)| name);
            let shared = [
                "Public", "Shared", "Default", "runner", "root", "user", "app", "build",
            ];
            people.extend(
                name.filter(|name| !name.is_empty() && !shared.contains(name))
                    .map(str::to_owned),
            );
        }
    }
    people
}

/// A frame that the report itself lists.
#[derive(Debug, Clone, Default)]
pub struct Listed {
    pub address: u64,
    pub function: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Thread {
    pub id: u64,
    pub name: Option<String>,
    pub registers: Registers,
    pub listed: Vec<Listed>,
}

/// Why the process ended.
#[derive(Debug, Clone, Default)]
pub struct Reason {
    pub kind: String,
    pub meaning: String,
    pub address: Option<u64>,
    pub access: Option<&'static str>,
    /// Whether the processor refused the address because no memory can have it.
    pub impossible: bool,
    /// What the program or the system wrote about it.
    pub message: Option<String>,
}

/// Memory of the process that the report holds.
#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub address: u64,
    pub size: u64,
    pub offset: u64,
}

/// How far below its stack a full stack points at most.
const BELOW_STACK: u64 = 1 << 20;

pub struct Memory<'h> {
    pub source: Source<'h>,
    segments: Vec<Segment>,
    /// Where code stands, if the report tells.
    code: Vec<Range<u64>>,
}

impl<'h> Memory<'h> {
    pub fn new(source: Source<'h>, mut segments: Vec<Segment>) -> Self {
        segments.retain(|segment| segment.size > 0);
        segments.sort_by_key(|segment| segment.address);
        Self {
            source,
            segments,
            code: Vec::new(),
        }
    }

    pub fn with_code(mut self, code: Vec<Range<u64>>) -> Self {
        self.code = code;
        self
    }

    /// Whether code can stand at this address, as far as the report tells.
    pub fn may_be_code(&self, address: u64) -> bool {
        self.code.is_empty() || self.code.iter().any(|range| range.contains(&address))
    }

    pub fn segment(&self, address: u64) -> Option<Segment> {
        let after = self
            .segments
            .partition_point(|segment| segment.address <= address);
        self.segments
            .get(after.checked_sub(1)?)
            .filter(|segment| address - segment.address < segment.size)
            .copied()
    }

    /// The next segment that starts at most `most` bytes above this address.
    fn segment_above(&self, address: u64, most: u64) -> Option<Segment> {
        let after = self
            .segments
            .partition_point(|segment| segment.address <= address);
        self.segments
            .get(after)
            .filter(|segment| segment.address - address <= most)
            .copied()
    }

    pub fn read(&self, address: u64, length: usize) -> PackResult<Vec<u8>> {
        let Some(segment) = self.segment(address) else {
            return Ok(Vec::new());
        };
        let inside = address - segment.address;
        let length = length.min(usize::try_from(segment.size - inside).unwrap_or(length));
        self.source
            .read(segment.offset.saturating_add(inside), length)
    }

    pub fn word(&self, address: u64, width: usize) -> Option<u64> {
        let bytes = self.read(address, width).ok()?;
        if width == 4 {
            Fields(&bytes).u32(0).map(u64::from)
        } else {
            Fields(&bytes).u64(0)
        }
    }
}

pub struct Report<'h> {
    pub format: &'static str,
    pub system: System,
    pub processor: Processor,
    pub system_version: Option<String>,
    pub program: Option<String>,
    pub modules: Vec<Module>,
    pub threads: Vec<Thread>,
    /// Place of the thread that crashed in `threads`.
    pub crashed: usize,
    pub reason: Reason,
    pub memory: Memory<'h>,
}

impl Report<'_> {
    pub fn people(&self) -> BTreeSet<String> {
        let files = self.threads.iter().flat_map(|thread| &thread.listed);
        people(
            self.modules
                .iter()
                .flat_map(|module| [Some(&module.path), module.debug_file.as_ref()])
                .chain(files.map(|frame| frame.file.as_ref()))
                .flatten()
                .map(String::as_str),
        )
    }

    pub fn module_at(&self, address: u64) -> Option<usize> {
        self.modules
            .iter()
            .position(|module| module.range().contains(&address))
    }

    pub fn stack_of(&self, thread: &Thread) -> Option<Range<u64>> {
        let pointer = thread.registers.get(self.processor.roles()[1])?;
        // WHY: when a stack is full, its pointer already stands below the part that exists.
        let segment = self
            .memory
            .segment(pointer)
            .or_else(|| self.memory.segment_above(pointer, BELOW_STACK))?;
        Some(pointer.max(segment.address)..segment.address + segment.size)
    }
}
