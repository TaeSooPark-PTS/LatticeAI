//! Explains a crash: reads a memory dump, a core file or a crash report, walks up the stacks,
//! finds the source lines with the symbol files, and points to the code in the code graph. All
//! of it happens on this computer without a network. Contents of memory never reach an answer.

mod analyze;
mod apple;
mod clean;
mod core;
mod graph;
mod minidump;
mod model;
mod reason;
mod source;
mod symbols;
mod unwind;

use std::sync::OnceLock;

use lattice_pack_sdk::{Blob, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request};

use crate::model::Report;
use crate::source::Source;

pub const LARGEST_TEXT: usize = 64 << 20;

#[derive(Debug, Default)]
pub struct CrashAnalyzer;

impl Pack for CrashAnalyzer {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        without_network()?;
        match request.action.as_str() {
            "analyze" => analyze::run(host, request),
            "scrub" => clean::run(host, request),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}

/// Takes the network and the right to start programs away from this process, for good. A dump
/// must not leave the computer, not even through a mistake in a library that reads it.
fn without_network() -> PackResult<bool> {
    static SEALED: OnceLock<Result<bool, String>> = OnceLock::new();
    SEALED
        .get_or_init(|| pack_confine::seal_self().map_err(|error| error.to_string()))
        .clone()
        .map_err(|error| {
            PackError::new(
                ErrorCode::Unavailable,
                format!("the network could not be switched off: {error}"),
            )
        })
}

pub(crate) fn crash(request: &Request) -> PackResult<&Blob> {
    request
        .blob("crash")
        .ok_or_else(|| PackError::invalid("a crash file is needed").at("/crash"))
}

/// What a file is, by its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Minidump,
    Core,
    Ips,
    Crash,
    Text,
}

pub(crate) fn format(source: &Source<'_>) -> PackResult<Format> {
    let start = source.read(0, 4_096)?;
    if start.starts_with(b"MDMP") {
        return Ok(Format::Minidump);
    }
    if start.starts_with(b"\x7fELF") {
        return if source::Fields(&start).u16(16) == Some(4) {
            Ok(Format::Core)
        } else {
            Err(
                PackError::invalid("this is a program, not a crash; give it as a symbol file")
                    .at("/crash"),
            )
        };
    }
    for (magic, name) in [
        (&b"PAGEDU"[..], "a memory dump of the whole Windows system"),
        (b"MZ", "a program, not a crash; give it as a symbol file"),
        (b"\xcf\xfa\xed\xfe", "a program or a core file of macOS"),
        (b"\x28\xb5\x2f\xfd", "packed with zstd; unpack it first"),
        (b"\x1f\x8b", "packed with gzip; unpack it first"),
        (b"PK\x03\x04", "a ZIP archive; unpack it first"),
    ] {
        if start.starts_with(magic) {
            return Err(PackError::unsupported(format!("this file is {name}")).at("/crash"));
        }
    }
    if source.size() > LARGEST_TEXT as u64 {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "text reports can have at most 64 MiB",
        )
        .at("/crash"));
    }
    if start.contains(&0) || start.is_empty() {
        return Err(
            PackError::unsupported("this is not a crash report of a known kind").at("/crash"),
        );
    }
    let text = String::from_utf8_lossy(&start);
    if text.trim_start().starts_with('{') && text.contains("\"") {
        return Ok(Format::Ips);
    }
    let whole = source.read(0, LARGEST_TEXT)?;
    let whole = String::from_utf8_lossy(&whole);
    if whole.contains("\nBinary Images:") && whole.contains("Exception Type:") {
        return Ok(Format::Crash);
    }
    Ok(Format::Text)
}

pub(crate) fn text(source: &Source<'_>) -> PackResult<String> {
    Ok(String::from_utf8_lossy(&source.read(0, LARGEST_TEXT)?).into_owned())
}

/// The report, or nothing when the file is a log of a program.
pub(crate) fn report(source: Source<'_>, format: Format) -> PackResult<Option<Report<'_>>> {
    match format {
        Format::Minidump => minidump::read(source).map(Some),
        Format::Core => core::read(source).map(Some),
        Format::Ips => {
            let text = text(&source)?;
            apple::ips(source, &text).map(Some)
        }
        Format::Crash => {
            let text = text(&source)?;
            apple::crash(source, &text).map(Some)
        }
        Format::Text => Ok(None),
    }
}
