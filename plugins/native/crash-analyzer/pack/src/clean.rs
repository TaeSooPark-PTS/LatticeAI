//! Writes a copy of a crash that is safe to share. The copy is built from a list of what may
//! stay, so that unknown parts of a file are left out and not carried along.

mod dump;
mod elf;
mod words;

use lattice_pack_sdk::{ErrorCode, Host, Outcome, PackError, PackResult, Request};
use pack_mask::{scan, Kind, Masker};
use serde_json::json;

use crate::analyze::masked;
use crate::model::{base_name, people, Registers, Report};
use crate::source::Source;
use crate::{format, report, text, Format};

/// Stands for an address that must not be told. It is no empty pointer.
const HIDDEN: u64 = 0x1000_0000;
/// Memory below a stack that a call may be about to use.
const BELOW_STACK: u64 = 4_096;
const LARGEST_COPY: u64 = 400 << 20;

/// What a copy holds and lacks, in words of the pack.
pub struct Copy {
    pub bytes: Vec<u8>,
    pub kept: Vec<&'static str>,
    pub removed: Vec<&'static str>,
}

/// Decides which numbers from the memory of the process may stay: places in code and in stacks,
/// which the way back needs, and nothing else.
pub struct Sieve {
    allowed: Vec<std::ops::Range<u64>>,
}

impl Sieve {
    fn new(report: &Report<'_>) -> Self {
        let mut allowed: Vec<_> = report.modules.iter().map(|module| module.range()).collect();
        allowed.extend(report.threads.iter().filter_map(|thread| {
            let stack = report.stack_of(thread)?;
            Some(stack.start.saturating_sub(BELOW_STACK)..stack.end)
        }));
        Self { allowed }
    }

    pub fn passes(&self, value: u64) -> bool {
        self.allowed.iter().any(|range| range.contains(&value))
    }

    /// An address that the crash itself names. A small one tells of an empty pointer.
    pub fn address(&self, value: u64) -> u64 {
        if value < 65_536 || self.passes(value) {
            value
        } else {
            HIDDEN
        }
    }

    pub fn registers<'r>(
        &'r self,
        registers: &'r Registers,
    ) -> impl Iterator<Item = (&'static str, u64)> + 'r {
        registers
            .0
            .iter()
            .copied()
            .filter(|(_, value)| self.passes(*value))
    }

    /// Clears every word of a stack that is no such place.
    pub fn stack(&self, bytes: &mut [u8], word: usize) {
        for bytes in bytes.chunks_mut(word) {
            let value = match *bytes {
                [a, b, c, d] => u64::from(u32::from_le_bytes([a, b, c, d])),
                [a, b, c, d, e, f, g, h] => u64::from_le_bytes([a, b, c, d, e, f, g, h]),
                _ => 0,
            };
            if !self.passes(value) {
                bytes.fill(0);
            }
        }
    }
}

pub fn run(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let blob = crate::crash(request)?;
    let source = Source::new(host, blob);
    let format = format(&source)?;
    let mut masker = Masker::new();
    host.progress(100, "reading the report");
    let (copy, name) = match format {
        Format::Minidump | Format::Core => {
            let Some(report) = report(source, format)? else {
                return Err(PackError::internal("a dump without a report"));
            };
            for person in report.people() {
                masker.learn(&person, Kind::Person);
            }
            let sieve = Sieve::new(&report);
            let stacks: u64 = report
                .threads
                .iter()
                .filter_map(|thread| report.stack_of(thread))
                .map(|stack| stack.end - stack.start)
                .sum();
            if stacks > LARGEST_COPY {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    "the stacks of all threads together are larger than 400 MiB",
                )
                .at("/crash"));
            }
            host.progress(400, "writing the copy");
            if format == Format::Core {
                (elf::copy(&report, &sieve, &mut masker)?, "crash-safe.core")
            } else {
                (dump::copy(&report, &sieve, &mut masker)?, "crash-safe.dmp")
            }
        }
        Format::Ips => {
            let text = text(&source)?;
            learn_people(&mut masker, &text);
            (words::ips(&text, &mut masker)?, "crash-safe.ips")
        }
        Format::Crash => {
            let text = text(&source)?;
            learn_people(&mut masker, &text);
            (words::crash(&text, &mut masker), "crash-safe.crash")
        }
        Format::Text => {
            let text = text(&source)?;
            learn_people(&mut masker, &text);
            (words::log(&text, &mut masker), "crash-safe.txt")
        }
    };
    host.progress(800, "checking the copy");
    let left: u64 = scan(&copy.bytes).values().sum();
    if left > 0 {
        return Err(PackError::internal(format!(
            "{left} values in the copy still look private, so no copy was written"
        )));
    }
    let kind = match format {
        Format::Minidump => "minidump",
        Format::Core => "core",
        Format::Ips | Format::Crash => "apple",
        Format::Text => "log",
    };
    let output = json!({
        "file": base_name(name),
        "format": kind,
        "before_bytes": blob.size,
        "after_bytes": copy.bytes.len(),
        "kept": copy.kept,
        "removed": copy.removed,
        "masked": masked(&masker),
        "left_over": left,
    });
    let media_type = if matches!(format, Format::Minidump | Format::Core) {
        "application/octet-stream"
    } else {
        "text/plain"
    };
    Ok(Outcome::json(output).with_file(name, media_type, copy.bytes))
}

fn learn_people(masker: &mut Masker, text: &str) {
    for person in people(text.split(['"', ' ', '\t', '\n', '(', ')'])) {
        masker.learn(&person, Kind::Person);
    }
}
