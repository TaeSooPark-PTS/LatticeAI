//! Puts the answer together.

use std::collections::{BTreeMap, BTreeSet};

use lattice_pack_sdk::{input, read_all, ErrorCode, Host, Outcome, PackError, PackResult, Request};
use pack_mask::{Kind, Masker};
use pack_trace::{is_own_file, is_own_function, Role};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::graph::CodeGraph;
use crate::model::{people, Processor, Report, Thread};
use crate::reason::{self, meaning};
use crate::source::Source;
use crate::symbols::{self, Place, SymbolFile};
use crate::unwind::{walk, Programs, Step, Trust};
use crate::{format, report, text};

const LARGEST_SYMBOLS: u64 = 1_536 << 20;
/// Addresses below this belong to no memory on any system.
const NOWHERE: u64 = 64 * 1024;
/// How far below the stack pointer a push may reach when the stack is full.
const BELOW_STACK: u64 = 1 << 20;

fn fifty() -> usize {
    50
}

#[derive(Deserialize)]
struct Analyze {
    #[serde(default)]
    all_threads: bool,
    #[serde(default = "fifty")]
    most_frames: usize,
    #[serde(default = "yes")]
    code_graph: bool,
}

fn yes() -> bool {
    true
}

/// A frame before anything is masked.
struct Frame {
    trust: Trust,
    module: Option<usize>,
    offset: Option<u64>,
    place: Place,
    inlined: bool,
    own: bool,
}

fn read_symbols(host: &dyn Host, request: &Request) -> PackResult<(Vec<SymbolFile>, Vec<Value>)> {
    let blobs = request.blobs.iter().filter(|blob| blob.slot == "symbols");
    let mut left = LARGEST_SYMBOLS;
    let (mut files, mut unreadable) = (Vec::new(), Vec::new());
    for blob in blobs {
        left = left.checked_sub(blob.size).ok_or_else(|| {
            PackError::new(
                ErrorCode::LimitExceeded,
                "all symbol files together can have at most 1.5 GiB",
            )
            .at("/symbols")
        })?;
        let bytes = read_all(host, blob, blob.size)?;
        match symbols::read(&blob.name, bytes) {
            Ok(found) => files.extend(found),
            Err(problem) => unreadable.push(json!({"file": blob.name, "problem": problem.0})),
        }
    }
    Ok((files, unreadable))
}

/// Symbol files of each module, the ones with lines first.
fn matching<'s>(report: &Report<'_>, files: &'s [SymbolFile]) -> Vec<Vec<&'s SymbolFile>> {
    report
        .modules
        .iter()
        .map(|module| {
            let mut fitting: Vec<_> = files
                .iter()
                .filter(|file| {
                    file.processor == report.processor
                        || matches!(Processor::Unknown, p if p == file.processor || p == report.processor)
                })
                .filter_map(|file| Some((file.fits(module)?, file)))
                .collect();
            fitting.sort_by_key(|(how, file)| (*how != "build", !file.has_lines()));
            fitting.into_iter().map(|(_, file)| file).collect()
        })
        .collect()
}

fn listed(thread: &Thread) -> Vec<Step> {
    thread
        .listed
        .iter()
        .enumerate()
        .map(|(at, frame)| Step {
            address: frame.address.saturating_sub(u64::from(at > 0)),
            trust: Trust::Listed,
        })
        .collect()
}

/// Finds the places of all addresses, one module after the other, since opening a symbol file
/// takes far longer than a lookup.
fn resolve(
    report: &Report<'_>,
    files: &[Vec<&SymbolFile>],
    addresses: &BTreeSet<u64>,
) -> BTreeMap<u64, Vec<Place>> {
    let mut wanted: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for address in addresses {
        if let Some(module) = report.module_at(*address) {
            wanted.entry(module).or_default().push(*address);
        }
    }
    let mut found: BTreeMap<u64, Vec<Place>> = BTreeMap::new();
    for (at, addresses) in wanted {
        let (Some(module), Some(files)) = (report.modules.get(at), files.get(at)) else {
            continue;
        };
        let inside: Vec<u64> = addresses
            .iter()
            .map(|address| address - module.base)
            .collect();
        for file in files {
            for (address, places) in addresses.iter().zip(file.places(&inside)) {
                let known = found.get(address);
                let has_line = |places: &[Place]| places.iter().any(|place| place.line.is_some());
                let better = match known {
                    None => !places.is_empty(),
                    Some(known) => !has_line(known) && has_line(&places),
                };
                if better {
                    found.insert(*address, places);
                }
            }
        }
    }
    found
}

fn frames(
    report: &Report<'_>,
    thread: &Thread,
    steps: &[Step],
    places: &BTreeMap<u64, Vec<Place>>,
) -> Vec<Frame> {
    let mut frames = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let module = report.module_at(step.address);
        let base = module
            .and_then(|at| report.modules.get(at))
            .map(|module| module.base);
        let given = thread.listed.get(at);
        let mut found = places.get(&step.address).cloned().unwrap_or_default();
        if found.is_empty() {
            found.push(Place {
                function: given
                    .and_then(|given| given.function.as_deref())
                    .map(symbols::demangled),
                file: given.and_then(|given| given.file.clone()),
                line: given.and_then(|given| given.line),
                column: None,
            });
        }
        let last = found.len() - 1;
        let system = module
            .and_then(|at| report.modules.get(at))
            .is_some_and(|module| !is_own_file(&module.path) || is_system(&module.path));
        for (depth, place) in found.into_iter().enumerate() {
            let own = match (&place.file, &place.function) {
                (Some(file), function) => {
                    is_own_file(file)
                        && !is_system(file)
                        && function.as_deref().is_none_or(is_own_function)
                }
                (None, Some(function)) => !system && is_own_function(function),
                (None, None) => module.is_some() && !system,
            };
            frames.push(Frame {
                trust: step.trust,
                module,
                offset: base.map(|base| step.address - base + u64::from(at > 0)),
                place,
                inlined: depth < last,
                own,
            });
        }
    }
    frames
}

fn is_system(path: &str) -> bool {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    [
        "/system/",
        "/usr/lib/",
        "/lib/x86_64",
        "/lib/aarch64",
        "/windows/system32/",
        "/windows/syswow64/",
        "/windows/winsxs/",
        "/vctools/",
        "/minkernel/",
        "linux-gate",
        "[vdso]",
        "/apex/",
        "/dyld",
    ]
    .iter()
    .any(|part| path.contains(part))
        || path.starts_with("d:/a/_work/")
}

struct Fault {
    place: &'static str,
    offset: Option<u64>,
    module: Option<usize>,
}

/// What kind of memory the bad address is in. The address itself may be part of a secret.
fn fault(report: &Report<'_>, address: u64) -> Fault {
    let simple = |place, offset| Fault {
        place,
        offset,
        module: None,
    };
    if address < NOWHERE {
        return simple("null", Some(address));
    }
    if let Some(module) = report.module_at(address) {
        return Fault {
            place: "module",
            offset: report
                .modules
                .get(module)
                .map(|module| address - module.base),
            module: Some(module),
        };
    }
    let held = report.memory.segment(address).is_some();
    let pointer = report
        .threads
        .get(report.crashed)
        .and_then(|thread| thread.registers.get(report.processor.roles()[1]));
    if let Some(pointer) = pointer {
        if !held && (pointer.saturating_sub(BELOW_STACK)..pointer + 4_096).contains(&address) {
            return simple("stack_end", None);
        }
    }
    if report
        .threads
        .iter()
        .filter_map(|thread| report.stack_of(thread))
        .any(|stack| stack.contains(&address))
    {
        return simple("stack", None);
    }
    let pattern = |bytes: &[u8]| {
        let all = address.to_le_bytes();
        bytes
            .iter()
            .any(|byte| all[1..6].iter().all(|at| at == byte))
    };
    if pattern(&[0xdd, 0xee, 0xfe, 0xe5, 0x5a, 0x6b]) {
        return simple("freed", None);
    }
    if pattern(&[0xcc, 0xcd, 0xa5, 0xaa, 0xbe]) {
        return simple("uninitialized", None);
    }
    let sign = address >> 47;
    if report.processor.word() == 8 && sign != 0 && sign != 0x1_ffff {
        return simple("impossible", None);
    }
    simple(if held { "memory" } else { "unmapped" }, None)
}

fn hints(report: &Report<'_>, fault: Option<&Fault>, frames: &[Frame], korean: bool) -> Vec<Value> {
    let mut hints = Vec::new();
    let mut hint = |code: &str, english: &str, in_korean: &str| {
        hints.push(json!({"code": code, "text": if korean { in_korean } else { english }}));
    };
    let place = fault.map_or("", |fault| fault.place);
    let mut names = BTreeMap::<&str, usize>::new();
    for name in frames
        .iter()
        .filter_map(|frame| frame.place.function.as_deref())
    {
        *names.entry(name).or_default() += 1;
    }
    let deep = names.values().any(|times| *times >= 20);
    if place == "stack_end" || report.reason.kind == "STACK_OVERFLOW" {
        if deep {
            hint(
                "endless_recursion",
                "A function calls itself without an end and fills the stack.",
                "함수가 자기 자신을 끝없이 불러 스택이 가득 찼습니다.",
            );
        } else {
            hint(
                "stack_overflow",
                "The stack is full, by deep calls or by large local data.",
                "호출이 너무 깊거나 지역 변수가 너무 커서 스택이 가득 찼습니다.",
            );
        }
    }
    let ran_away = frames.first().is_some_and(|frame| frame.module.is_none());
    if ran_away && !frames.is_empty() && frames[0].trust == Trust::Register {
        hint(
            "bad_call",
            "The program jumped to a place without code, through a bad function pointer or a damaged stack.",
            "잘못된 함수 포인터나 손상된 스택 때문에 코드가 없는 곳으로 이동했습니다.",
        );
    }
    match place {
        "null" if !ran_away => hint(
            "null_pointer",
            "The code uses a pointer or an object that is empty.",
            "비어 있는 포인터나 객체를 사용했습니다.",
        ),
        "freed" => hint(
            "use_after_free",
            "The address looks like memory that was already given back.",
            "이미 해제한 메모리를 사용한 것으로 보입니다.",
        ),
        "uninitialized" => hint(
            "uninitialized_memory",
            "The address looks like memory that was never filled.",
            "초기화하지 않은 메모리를 사용한 것으로 보입니다.",
        ),
        "impossible" => hint(
            "corrupt_pointer",
            "A pointer was overwritten with something that is no address.",
            "포인터가 주소가 아닌 값으로 덮어써졌습니다.",
        ),
        _ => {}
    }
    let gave_up = ["SIGABRT", "EXC_CRASH", "STACK_BUFFER_OVERRUN"]
        .iter()
        .any(|kind| report.reason.kind.starts_with(kind));
    if gave_up {
        hint(
            "gave_up",
            "The program ended itself, usually after a failed check or an error that nobody handled.",
            "실패한 검사나 처리하지 않은 오류 때문에 프로그램이 스스로 끝냈습니다.",
        );
    }
    hints
}

fn shown_frame(
    frame: &Frame,
    report: &Report<'_>,
    masker: &mut Masker,
    graph: &mut Option<CodeGraph<'_>>,
) -> PackResult<Value> {
    let mut fields = Map::new();
    let place = &frame.place;
    if let Some(function) = &place.function {
        fields.insert("function".into(), json!(masker.text(function)));
    }
    if let Some(file) = &place.file {
        fields.insert("file".into(), json!(masker.text(file)));
    }
    if let Some(line) = place.line {
        fields.insert("line".into(), json!(line));
    }
    if let Some(column) = place.column {
        fields.insert("column".into(), json!(column));
    }
    if let Some(module) = frame.module.and_then(|at| report.modules.get(at)) {
        fields.insert("module".into(), json!(masker.text(module.name())));
        fields.insert("offset".into(), json!(frame.offset));
    }
    fields.insert("own".into(), json!(frame.own));
    fields.insert("inlined".into(), json!(frame.inlined));
    fields.insert("found_by".into(), json!(frame.trust.name()));
    let code = match graph {
        Some(graph) if frame.own => {
            graph.find(place.function.as_deref(), place.file.as_deref(), place.line)?
        }
        _ => Value::Null,
    };
    fields.insert("code".into(), code);
    Ok(Value::Object(fields))
}

pub fn run(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wish: Analyze = input(request)?;
    let korean = request.locale.starts_with("ko");
    let blob = crate::crash(request)?;
    let source = Source::new(host, blob);
    let format = format(&source)?;
    let mut graph = wish.code_graph.then(|| CodeGraph::new(host));
    let mut masker = Masker::new();
    host.progress(50, "reading the report");
    let log = if format == crate::Format::Text {
        text(&source)?
    } else {
        String::new()
    };
    let Some(report) = report(source, format)? else {
        return from_log(&log, &wish, korean, &mut masker, &mut graph);
    };
    for person in report.people() {
        masker.learn(&person, Kind::Person);
    }
    let (files, unreadable) = read_symbols(host, request)?;
    host.progress(300, "walking up the stacks");
    let matched = matching(&report, &files);
    let programs = Programs::new(&report, matched);
    let mut steps = Vec::new();
    let mut addresses = BTreeSet::new();
    for (at, thread) in report.threads.iter().enumerate() {
        let shown = at == report.crashed || wish.all_threads;
        let mut found = match (shown, thread.listed.is_empty()) {
            (false, _) => Vec::new(),
            (true, true) => walk(&report, &programs, thread),
            (true, false) => listed(thread),
        };
        if at != report.crashed {
            found.truncate(wish.most_frames);
        }
        addresses.extend(found.iter().map(|step| step.address));
        steps.push(found);
    }
    host.progress(500, "finding the source lines");
    let places = resolve(&report, &programs.files, &addresses);
    let mut threads = Vec::new();
    let mut crash_frames = Vec::new();
    let mut top = Value::Null;
    let mut used = BTreeSet::new();
    let order = std::iter::once(report.crashed)
        .chain((0..report.threads.len()).filter(|at| *at != report.crashed));
    for at in order {
        let (Some(thread), Some(steps)) = (report.threads.get(at), steps.get(at)) else {
            continue;
        };
        let crashed = at == report.crashed;
        if !crashed && !wish.all_threads {
            continue;
        }
        let found = frames(&report, thread, steps, &places);
        used.extend(found.iter().filter_map(|frame| frame.module));
        let shown = found
            .iter()
            .take(wish.most_frames)
            .map(|frame| shown_frame(frame, &report, &mut masker, &mut graph))
            .collect::<PackResult<Vec<_>>>()?;
        if crashed {
            top = found
                .iter()
                .position(|frame| frame.own && frame.place.function.is_some())
                .and_then(|at| shown.get(at).cloned())
                .unwrap_or(Value::Null);
        }
        threads.push(json!({
            "id": thread.id,
            "name": thread.name.as_deref().map(|name| masker.text(name)),
            "crashed": crashed,
            "frames": shown,
            "all_frames": found.len() <= wish.most_frames,
        }));
        if crashed {
            crash_frames = found;
        }
    }
    let fault = if report.reason.impossible {
        Some(Fault {
            place: "impossible",
            offset: None,
            module: None,
        })
    } else {
        report.reason.address.map(|address| fault(&report, address))
    };
    let hints = hints(&report, fault.as_ref(), &crash_frames, korean);
    let modules: Vec<Value> = report
        .modules
        .iter()
        .enumerate()
        .filter(|(at, _)| used.contains(at))
        .map(|(at, module)| {
            let fitting = programs
                .files
                .get(at)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let state = if fitting.iter().any(|file| file.has_lines()) {
                "lines"
            } else if !fitting.is_empty() {
                "names"
            } else if files.iter().any(|file| file.is_other_build(module)) {
                "other_build"
            } else {
                "missing"
            };
            json!({
                "name": masker.text(module.name()),
                "build": module.ids.first(),
                "symbols": state,
                "debug_file": module
                    .debug_file
                    .as_deref()
                    .map(|file| masker.text(crate::model::base_name(file))),
            })
        })
        .collect();
    let reason = &report.reason;
    let signature = signature(&reason.kind, &top);
    let output = json!({
        "format": report.format,
        "system": report.system.name(),
        "system_version": report.system_version.as_deref().map(|version| masker.text(version)),
        "processor": report.processor.name(),
        "program": report.program.as_deref().map(|program| masker.text(program)),
        "signature": signature,
        "reason": {
            "kind": reason.kind,
            "meaning": meaning(&reason.meaning, korean),
            "message": reason.message.as_deref().map(|message| masker.text(message)),
            "access": reason.access,
            "fault": fault.map(|fault| json!({
                "in": fault.place,
                "offset": fault.offset,
                "module": fault
                    .module
                    .and_then(|at| report.modules.get(at))
                    .map(|module| masker.text(module.name())),
            })),
        },
        "hints": hints,
        "place": top,
        "threads": threads,
        "thread_count": report.threads.len(),
        "modules": modules,
        "unreadable_symbols": unreadable,
        "masked": masked(&masker),
    });
    Ok(Outcome::json(output))
}

pub fn masked(masker: &Masker) -> Value {
    masker
        .counts()
        .iter()
        .map(|(kind, times)| (kind.name().to_owned(), json!(times)))
        .collect::<Map<_, _>>()
        .into()
}

fn signature(kind: &str, place: &Value) -> String {
    let field = |name: &str| place.get(name).and_then(Value::as_str);
    let line = place.get("line").and_then(Value::as_u64);
    match (
        field("file").map(crate::model::base_name),
        line,
        field("function"),
    ) {
        (Some(file), Some(line), _) => format!("{kind} at {file}:{line}"),
        (_, _, Some(function)) => format!("{kind} in {function}"),
        _ => kind.to_owned(),
    }
}

/// Answers for a log with a stack trace of Python, Java, JavaScript, Go, Rust, C and others.
fn from_log(
    log: &str,
    wish: &Analyze,
    korean: bool,
    masker: &mut Masker,
    graph: &mut Option<CodeGraph<'_>>,
) -> PackResult<Outcome> {
    let traces = pack_trace::read(log);
    let files = traces.iter().flat_map(|trace| &trace.frames);
    for person in people(files.filter_map(|frame| frame.file.as_deref())) {
        masker.learn(&person, Kind::Person);
    }
    let Some(main) = pack_trace::main_crash(&traces) else {
        return Err(PackError::invalid("no crash was found in this text").at("/crash"));
    };
    let mut threads = Vec::new();
    let mut top = Value::Null;
    let others = traces.iter().filter(|trace| !std::ptr::eq(*trace, main));
    for (at, trace) in std::iter::once(main).chain(others).enumerate() {
        let crashed = at == 0;
        if !crashed && !wish.all_threads && trace.role == Role::Context {
            continue;
        }
        let mut frames = Vec::new();
        for frame in trace.frames.iter().take(wish.most_frames) {
            let mut fields = Map::new();
            for (name, value) in [
                ("function", &frame.function),
                ("file", &frame.file),
                ("module", &frame.module),
            ] {
                if let Some(value) = value {
                    fields.insert(name.into(), json!(masker.text(value)));
                }
            }
            for (name, value) in [("line", frame.line), ("column", frame.column)] {
                if let Some(value) = value {
                    fields.insert(name.into(), json!(value));
                }
            }
            fields.insert("own".into(), json!(frame.own));
            fields.insert("inlined".into(), json!(false));
            fields.insert("found_by".into(), json!(Trust::Listed.name()));
            let code = match graph {
                Some(graph) if frame.own => {
                    graph.find(frame.function.as_deref(), frame.file.as_deref(), frame.line)?
                }
                _ => Value::Null,
            };
            fields.insert("code".into(), code);
            frames.push(Value::Object(fields));
        }
        if crashed {
            top = frames
                .iter()
                .find(|frame| frame.get("own") == Some(&json!(true)))
                .or_else(|| frames.first())
                .cloned()
                .unwrap_or(Value::Null);
        }
        threads.push(json!({
            "id": at,
            "name": trace.thread.as_deref().map(|name| masker.text(name)),
            "crashed": crashed,
            "frames": frames,
            "all_frames": trace.frames.len() <= wish.most_frames,
        }));
    }
    let kind = masker.text(&main.kind);
    let output = json!({
        "format": "log",
        "system": "unknown",
        "system_version": null,
        "processor": "unknown",
        "program": null,
        "signature": signature(&kind, &top),
        "reason": {
            "kind": kind,
            "meaning": meaning(reason::NOBODY_HANDLED, korean),
            "message": masker.text(&main.message),
            "access": null,
            "fault": null,
        },
        "hints": [],
        "place": top,
        "thread_count": threads.len(),
        "threads": threads,
        "modules": [],
        "unreadable_symbols": [],
        "masked": masked(masker),
    });
    Ok(Outcome::json(output))
}
