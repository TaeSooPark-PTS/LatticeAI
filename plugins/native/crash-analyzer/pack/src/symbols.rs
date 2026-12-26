//! Reads programs and their symbol files: ELF and Mach-O with DWARF, PE, and PDB.

use std::io::Cursor;
use std::ops::Range;
use std::sync::Arc;

use framehop::{ExplicitModuleSectionInfo, Module as UnwindModule};
use gimli::{EndianArcSlice, RunTimeEndian};
use object::read::macho::{FatArch, MachOFatFile32, MachOFatFile64};
use object::{
    Architecture, BinaryFormat, ExportTarget, FileKind, NameOrOrdinal, Object, ObjectSection,
    ObjectSegment, ObjectSymbol, SectionKind,
};
use pdb_addr2line::pdb::PDB;
use pdb_addr2line::ContextPdbData;

use crate::core::ids_of;
use crate::model::{base_name, Module, Processor};
use crate::source::hex;

/// The kind of a Mach-O file that holds debug information only.
const DSYM: u32 = 10;

/// Where an address stands in the source code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub function: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

struct Function {
    start: u64,
    size: u64,
    name: String,
}

struct Code {
    range: Range<u64>,
    bytes: Vec<u8>,
}

enum Content {
    /// A program or a symbol file with DWARF, and where it starts in its own numbering.
    Object {
        bytes: Arc<Vec<u8>>,
        slice: Range<usize>,
        base: u64,
        functions: Vec<Function>,
        code: Vec<Code>,
        has_lines: bool,
    },
    Pdb {
        bytes: Arc<Vec<u8>>,
        functions: Vec<Function>,
    },
}

/// One program or symbol file that the user gave.
pub struct SymbolFile {
    pub name: String,
    pub ids: Vec<String>,
    pub processor: Processor,
    content: Content,
}

pub struct Unreadable(pub String);

fn processor(architecture: Architecture) -> Processor {
    match architecture {
        Architecture::X86_64 | Architecture::X86_64_X32 => Processor::X86_64,
        Architecture::I386 => Processor::X86,
        Architecture::Aarch64 => Processor::Arm64,
        Architecture::Arm => Processor::Arm,
        _ => Processor::Unknown,
    }
}

fn slices(bytes: &[u8]) -> Result<Vec<Range<usize>>, Unreadable> {
    fn all<A: FatArch>(arches: &[A]) -> Vec<Range<usize>> {
        arches
            .iter()
            .filter_map(|arch| {
                let (start, size) = arch.file_range();
                let start = usize::try_from(start).ok()?;
                Some(start..start.checked_add(usize::try_from(size).ok()?)?)
            })
            .collect()
    }
    let bad = |error: object::read::Error| Unreadable(error.to_string());
    Ok(match FileKind::parse(bytes).map_err(bad)? {
        FileKind::MachOFat32 => all(MachOFatFile32::parse(bytes).map_err(bad)?.arches()),
        FileKind::MachOFat64 => all(MachOFatFile64::parse(bytes).map_err(bad)?.arches()),
        _ => std::iter::once(0..bytes.len()).collect(),
    })
}

fn pdb(name: &str, bytes: Vec<u8>) -> Result<SymbolFile, Unreadable> {
    let bytes = Arc::new(bytes);
    let bad = |error: pdb_addr2line::pdb::Error| Unreadable(error.to_string());
    let mut file = PDB::open(Cursor::new(Shared(Arc::clone(&bytes)))).map_err(bad)?;
    let guid = file.pdb_information().map_err(bad)?.guid;
    let machine = file
        .debug_information()
        .and_then(|about| about.machine_type());
    use pdb_addr2line::pdb::MachineType;
    let processor = match machine {
        Ok(MachineType::Amd64) => Processor::X86_64,
        Ok(MachineType::X86) => Processor::X86,
        Ok(MachineType::Arm64) => Processor::Arm64,
        _ => Processor::Unknown,
    };
    let data = ContextPdbData::try_from_pdb(file).map_err(|error| Unreadable(error.to_string()))?;
    let functions = data
        .make_context()
        .map_err(|error| Unreadable(error.to_string()))?
        .functions()
        .map(|function| Function {
            start: u64::from(function.start_rva),
            size: function
                .end_rva
                .map_or(0, |end| u64::from(end.saturating_sub(function.start_rva))),
            name: String::new(),
        })
        .collect::<Vec<_>>();
    Ok(SymbolFile {
        name: name.to_owned(),
        ids: vec![guid.simple().to_string()],
        processor,
        content: Content::Pdb {
            bytes,
            functions: sorted(functions),
        },
    })
}

struct Shared(Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

/// Reads one file. A program for several processors gives one entry for each.
pub fn read(name: &str, bytes: Vec<u8>) -> Result<Vec<SymbolFile>, Unreadable> {
    if bytes.starts_with(b"Microsoft C/C++ MSF 7.00") {
        return pdb(name, bytes).map(|file| vec![file]);
    }
    let bytes = Arc::new(bytes);
    slices(&bytes)?
        .into_iter()
        .map(|slice| object(name, &bytes, slice))
        .collect()
}

fn object(name: &str, bytes: &Arc<Vec<u8>>, slice: Range<usize>) -> Result<SymbolFile, Unreadable> {
    let data = bytes
        .get(slice.clone())
        .ok_or_else(|| Unreadable("a part of the file is missing".to_owned()))?;
    let file = object::File::parse(data).map_err(|error| Unreadable(error.to_string()))?;
    let mut ids = Vec::new();
    if let Ok(Some(id)) = file.build_id() {
        ids.extend(ids_of(id));
    }
    if let Ok(Some(id)) = file.mach_uuid() {
        ids.push(hex(&id));
    }
    if let Ok(Some(about)) = file.pdb_info() {
        let raw = about.guid();
        let mut fields = raw;
        fields[..4].reverse();
        fields[4..6].reverse();
        fields[6..8].reverse();
        ids.extend([hex(&fields), hex(&raw)]);
    }
    if file.format() == BinaryFormat::Pe {
        ids.extend(pe_id(data));
    }
    let base = match file.format() {
        BinaryFormat::Elf => {
            file.segments()
                .map(|segment| segment.address())
                .min()
                .unwrap_or(0)
                / 4_096
                * 4_096
        }
        BinaryFormat::MachO => file
            .segments()
            .find(|segment| matches!(segment.name(), Ok(Some("__TEXT"))))
            .map_or(0, |segment| segment.address()),
        _ => file.relative_address_base(),
    };
    // WHY: a dSYM lists the code sections of the program without holding them.
    let only_names =
        file.format() == BinaryFormat::MachO && crate::source::Fields(data).u32(12) == Some(DSYM);
    Ok(SymbolFile {
        name: name.to_owned(),
        ids,
        processor: processor(file.architecture()),
        content: Content::Object {
            functions: functions(&file),
            code: file
                .sections()
                .filter(|section| !only_names && section.kind() == SectionKind::Text)
                .filter_map(|section| {
                    let bytes = section.data().ok()?.to_vec();
                    Some(Code {
                        range: section.address()..section.address() + bytes.len() as u64,
                        bytes,
                    })
                })
                .collect(),
            has_lines: file.section_by_name(".debug_line").is_some(),
            bytes: Arc::clone(bytes),
            slice,
            base,
        },
    })
}

/// Time and size, as Windows names a program in its reports.
fn pe_id(data: &[u8]) -> Option<String> {
    let fields = crate::source::Fields(data);
    let header = fields.u32(60)? as usize;
    Some(format!(
        "{:08x}{:x}",
        fields.u32(header + 8)?,
        fields.u32(header + 80)?
    ))
}

fn functions(file: &object::File<'_>) -> Vec<Function> {
    let mut functions: Vec<Function> = file
        .symbols()
        .chain(file.dynamic_symbols())
        .filter(|symbol| symbol.is_definition() && symbol.kind() == object::SymbolKind::Text)
        .filter_map(|symbol| {
            Some(Function {
                start: symbol.address(),
                size: symbol.size(),
                name: symbol
                    .name()
                    .ok()
                    .filter(|name| !name.is_empty())?
                    .to_owned(),
            })
        })
        .collect();
    for export in file.exports().into_iter().flatten().flatten() {
        if let (NameOrOrdinal::Name(name), ExportTarget::Address { address }) =
            (export.name(), export.target())
        {
            functions.push(Function {
                start: address,
                size: 0,
                name: String::from_utf8_lossy(name).into_owned(),
            });
        }
    }
    sorted(functions)
}

fn sorted(mut functions: Vec<Function>) -> Vec<Function> {
    functions.sort_by(|a, b| (a.start, b.size).cmp(&(b.start, a.size)));
    functions.dedup_by_key(|function| function.start);
    functions
}

type Slice = EndianArcSlice<RunTimeEndian>;

fn lines(file: &object::File<'_>) -> Option<addr2line::Context<Slice>> {
    let endian = if file.is_little_endian() {
        RunTimeEndian::Little
    } else {
        RunTimeEndian::Big
    };
    let load = |id: gimli::SectionId| -> Result<Slice, gimli::Error> {
        let data = file
            .section_by_name(id.name())
            .and_then(|section| section.uncompressed_data().ok())
            .unwrap_or_default();
        Ok(EndianArcSlice::new(Arc::from(&*data), endian))
    };
    addr2line::Context::from_dwarf(gimli::Dwarf::load(load).ok()?).ok()
}

impl SymbolFile {
    pub fn has_lines(&self) -> bool {
        match &self.content {
            Content::Object { has_lines, .. } => *has_lines,
            Content::Pdb { .. } => true,
        }
    }

    pub fn is_program(&self) -> bool {
        matches!(&self.content, Content::Object { code, .. } if !code.is_empty())
    }

    /// Whether this file belongs to the module, by the name of the build. Without one in the
    /// report the file name decides. Answers nothing when they do not belong together.
    pub fn fits(&self, module: &Module) -> Option<&'static str> {
        if !module.ids.is_empty() && !self.ids.is_empty() {
            return module
                .ids
                .iter()
                .any(|id| self.ids.contains(id))
                .then_some("build");
        }
        let own = stem(&self.name);
        let named = module.debug_file.as_deref().map(stem);
        (own == stem(&module.path) || Some(own) == named).then_some("name")
    }

    /// The same name with another build, which would give wrong lines.
    pub fn is_other_build(&self, module: &Module) -> bool {
        self.fits(module).is_none() && stem(&self.name) == stem(&module.path)
    }

    /// Places of addresses that are counted from the start of the module, innermost first.
    pub fn places(&self, addresses: &[u64]) -> Vec<Vec<Place>> {
        match &self.content {
            Content::Object {
                bytes,
                slice,
                base,
                functions,
                has_lines,
                ..
            } => {
                let file = has_lines
                    .then(|| object::File::parse(bytes.get(slice.clone())?).ok())
                    .flatten();
                let context = file.as_ref().and_then(lines);
                addresses
                    .iter()
                    .map(|address| {
                        let address = base.wrapping_add(*address);
                        let mut places = context
                            .as_ref()
                            .and_then(|context| dwarf_places(context, address))
                            .unwrap_or_default();
                        let outer = function_at(functions, address).map(demangled);
                        match places.last_mut() {
                            Some(last) if last.function.is_none() => last.function = outer,
                            None if outer.is_some() => places.push(Place {
                                function: outer,
                                ..Place::default()
                            }),
                            _ => {}
                        }
                        places
                    })
                    .collect()
            }
            Content::Pdb { bytes, .. } => {
                pdb_places(bytes, addresses).unwrap_or_else(|| vec![Vec::new(); addresses.len()])
            }
        }
    }

    /// Whether the address lies inside a function, behind its first instruction.
    pub fn is_inside_function(&self, address: u64) -> bool {
        let (base, functions) = match &self.content {
            Content::Object {
                base, functions, ..
            } => (*base, functions),
            Content::Pdb { functions, .. } => (0, functions),
        };
        let address = base.wrapping_add(address);
        function_at(functions, address.wrapping_sub(1)).is_some()
    }

    /// Where the function that holds this address starts.
    pub fn function_start(&self, address: u64) -> Option<u64> {
        let (base, functions) = match &self.content {
            Content::Object {
                base, functions, ..
            } => (*base, functions),
            Content::Pdb { functions, .. } => (0, functions),
        };
        let address = base.wrapping_add(address);
        function_at(functions, address)?;
        functions
            .partition_point(|function| function.start <= address)
            .checked_sub(1)
            .and_then(|at| functions.get(at))
            .map(|function| function.start)
    }

    /// Whether the instruction before this address is a call, which makes it a way back.
    pub fn follows_call(&self, address: u64) -> bool {
        let Content::Object { base, code, .. } = &self.content else {
            return false;
        };
        let address = base.wrapping_add(address);
        let Some((code, at)) = code.iter().find_map(|code| {
            let inside = address.checked_sub(code.range.start)?;
            (address <= code.range.end).then_some((code, usize::try_from(inside).ok()?))
        }) else {
            return false;
        };
        let byte = |back: usize| {
            at.checked_sub(back)
                .and_then(|at| code.bytes.get(at))
                .copied()
        };
        if self.processor == Processor::Arm64 {
            let word = at
                .checked_sub(4)
                .and_then(|at| crate::source::Fields(&code.bytes).u32(at));
            return at % 4 == 0
                && word.is_some_and(|word| {
                    word & 0xfc00_0000 == 0x9400_0000 || word & 0xffff_fc1f == 0xd63f_0000
                });
        }
        byte(5) == Some(0xe8)
            || [2, 3, 4, 6, 7].iter().any(|back| {
                byte(*back) == Some(0xff) && byte(back - 1).is_some_and(|next| next >> 3 & 7 == 2)
            })
    }

    /// What the walk up the stack needs to know about this file.
    pub fn unwinding(&self, module: &Module) -> Option<UnwindModule<Vec<u8>>> {
        let Content::Object {
            bytes, slice, base, ..
        } = &self.content
        else {
            return None;
        };
        if !self.is_program() {
            return None;
        }
        let file = object::File::parse(bytes.get(slice.clone())?).ok()?;
        let find = |names: [&str; 2]| names.iter().find_map(|name| file.section_by_name(name));
        let range = |names: [&str; 2]| {
            find(names).map(|section| section.address()..section.address() + section.size())
        };
        let data = |names: [&str; 2]| {
            find(names)
                .and_then(|section| section.uncompressed_data().ok())
                .filter(|data| !data.is_empty())
                .map(std::borrow::Cow::into_owned)
        };
        let is_elf = file.format() == BinaryFormat::Elf;
        let text_segment = file
            .segments()
            .find(|segment| matches!(segment.name(), Ok(Some("__TEXT"))));
        let info = ExplicitModuleSectionInfo {
            base_svma: if is_elf { 0 } else { *base },
            text_svma: range([".text", "__text"]),
            text: data([".text", "__text"]),
            stubs_svma: range(["__stubs", "__stubs"]),
            stub_helper_svma: range(["__stub_helper", "__stub_helper"]),
            got_svma: range([".got", "__got"]),
            unwind_info: data(["__unwind_info", "__unwind_info"]),
            eh_frame_svma: range([".eh_frame", "__eh_frame"]),
            eh_frame: data([".eh_frame", "__eh_frame"]),
            eh_frame_hdr_svma: range([".eh_frame_hdr", ".eh_frame_hdr"]),
            eh_frame_hdr: data([".eh_frame_hdr", ".eh_frame_hdr"]),
            debug_frame: data([".debug_frame", "__debug_frame"]),
            text_segment_svma: text_segment
                .as_ref()
                .map(|segment| segment.address()..segment.address() + segment.size()),
            text_segment: text_segment
                .and_then(|segment| segment.data().ok())
                .map(<[u8]>::to_vec),
            pdata: data([".pdata", ".pdata"]),
            rdata_svma: range([".rdata", ".rdata"]),
            rdata: data([".rdata", ".rdata"]),
            xdata_svma: range([".xdata", ".xdata"]),
            xdata: data([".xdata", ".xdata"]),
        };
        let known = info.eh_frame.is_some()
            || info.debug_frame.is_some()
            || info.unwind_info.is_some()
            || info.pdata.is_some();
        known.then(|| {
            let start = if is_elf {
                module.base.wrapping_sub(*base)
            } else {
                module.base
            };
            UnwindModule::new(self.name.clone(), module.range(), start, info)
        })
    }
}

fn stem(path: &str) -> &str {
    let name = base_name(path);
    [".debug", ".dbg", ".pdb", ".exe", ".dll", ".dSYM", ".dwp"]
        .iter()
        .find_map(|ending| name.strip_suffix(ending))
        .unwrap_or(name)
}

fn function_at(functions: &[Function], address: u64) -> Option<&str> {
    let after = functions.partition_point(|function| function.start <= address);
    let function = functions.get(after.checked_sub(1)?)?;
    let inside = address - function.start;
    let fits = if function.size > 0 {
        inside < function.size
    } else {
        inside < 1 << 20
    };
    fits.then_some(&function.name)
}

fn dwarf_places(context: &addr2line::Context<Slice>, address: u64) -> Option<Vec<Place>> {
    let mut frames = context.find_frames(address).skip_all_loads().ok()?;
    let mut places = Vec::new();
    while let Ok(Some(frame)) = frames.next() {
        places.push(Place {
            function: frame
                .function
                .and_then(|function| Some(demangled(&function.raw_name().ok()?))),
            file: frame
                .location
                .as_ref()
                .and_then(|place| place.file)
                .map(str::to_owned),
            line: frame
                .location
                .as_ref()
                .and_then(|place| place.line)
                .filter(|line| *line > 0),
            column: frame
                .location
                .as_ref()
                .and_then(|place| place.column)
                .filter(|column| *column > 0),
        });
    }
    Some(places)
}

fn pdb_places(bytes: &Arc<Vec<u8>>, addresses: &[u64]) -> Option<Vec<Vec<Place>>> {
    let file = PDB::open(Cursor::new(Shared(Arc::clone(bytes)))).ok()?;
    let data = ContextPdbData::try_from_pdb(file).ok()?;
    let context = data.make_context().ok()?;
    Some(
        addresses
            .iter()
            .map(|address| {
                let found = u32::try_from(*address)
                    .ok()
                    .and_then(|address| context.find_frames(address).ok()?);
                found
                    .map(|found| found.frames)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|frame| Place {
                        function: frame.function.as_deref().map(demangled),
                        file: frame.file.map(std::borrow::Cow::into_owned),
                        line: frame.line,
                        column: None,
                    })
                    .collect()
            })
            .collect(),
    )
}

/// The name as it stands in the source code, without the arguments of C++.
pub fn demangled(name: &str) -> String {
    let plain = name.strip_prefix('_').unwrap_or(name);
    for name in [name, plain] {
        if let Ok(name) = rustc_demangle::try_demangle(name) {
            return format!("{name:#}");
        }
        if name.starts_with("_Z") {
            if let Ok(symbol) = cpp_demangle::Symbol::new(name) {
                let options = cpp_demangle::DemangleOptions::new()
                    .no_params()
                    .no_return_type();
                if let Ok(name) = symbol.demangle_with_options(&options) {
                    return name;
                }
            }
        }
        if name.starts_with('?') {
            let flags = msvc_demangler::DemangleFlags::NAME_ONLY;
            if let Ok(name) = msvc_demangler::demangle(name, flags) {
                return name;
            }
        }
    }
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{demangled, stem};

    #[test]
    fn names_read_as_in_the_source() {
        for (name, wanted) in [
            (
                "_ZN4shop5order5parse17h0123456789abcdefE",
                "shop::order::parse",
            ),
            ("_ZN4shop5Order5totalEid", "shop::Order::total"),
            ("__ZN4shop5Order5totalEid", "shop::Order::total"),
            ("?total@Order@shop@@QEAAHH@Z", "shop::Order::total"),
            ("main", "main"),
            ("_주문", "_주문"),
        ] {
            assert_eq!(demangled(name), wanted);
        }
    }

    #[test]
    fn symbol_files_are_found_by_their_name() {
        assert_eq!(stem("/usr/lib/debug/shop.debug"), "shop");
        assert_eq!(stem("C:\\build\\Shop.pdb"), "Shop");
        assert_eq!(stem("libc.so.6"), "libc.so.6");
    }
}
