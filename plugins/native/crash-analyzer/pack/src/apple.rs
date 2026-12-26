//! Reads the crash reports of macOS and iOS: `.ips` files and the older `.crash` text.

use lattice_pack_sdk::{PackError, PackResult};
use serde_json::Value;

use crate::model::{
    Listed, Memory, Module, Processor, Reason, Registers, Report, System, Thread, MOST_MODULES,
    MOST_THREADS,
};
use crate::source::Source;

const MOST_FRAMES: usize = 512;

fn broken(what: &str) -> PackError {
    PackError::invalid(format!("the crash report is damaged: {what}")).at("/crash")
}

fn text<'v>(value: &'v Value, at: &str) -> Option<&'v str> {
    value
        .pointer(at)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn number(value: &Value, at: &str) -> Option<u64> {
    value.pointer(at).and_then(Value::as_u64)
}

fn list<'v>(value: &'v Value, at: &str) -> &'v [Value] {
    value
        .pointer(at)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn plain_id(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_hexdigit)
        .collect::<String>()
        .to_lowercase()
}

fn processor(name: &str) -> Processor {
    let name = name.to_ascii_lowercase();
    if name.contains("arm64") || name.contains("arm-64") {
        Processor::Arm64
    } else if name.contains("arm") {
        Processor::Arm
    } else if name.contains("x86-64") || name.contains("x86_64") {
        Processor::X86_64
    } else if name.contains("x86") {
        Processor::X86
    } else {
        Processor::Unknown
    }
}

fn system(name: &str) -> System {
    if name.contains("mac") || name.contains("OS X") {
        System::Macos
    } else if name.contains("OS") {
        System::Ios
    } else {
        System::Unknown
    }
}

/// What the kernel's words about the address mean.
fn address(detail: &str) -> Option<u64> {
    let start = detail.find("0x")? + 2;
    let digits: String = detail
        .get(start..)?
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    u64::from_str_radix(&digits, 16).ok()
}

fn reason(kind: &str, signal: &str, detail: &str, message: &[String]) -> Reason {
    let number = match kind {
        "EXC_BAD_ACCESS" => 1,
        "EXC_BAD_INSTRUCTION" => 2,
        "EXC_ARITHMETIC" => 3,
        "EXC_SOFTWARE" => 5,
        "EXC_BREAKPOINT" => 6,
        "EXC_CRASH" => 10,
        "EXC_RESOURCE" => 11,
        "EXC_GUARD" => 12,
        _ => 0,
    };
    let at = address(detail);
    let known = crate::reason::apple(number, 0, at.unwrap_or(0));
    Reason {
        kind: match (kind, signal) {
            ("", signal) => signal.to_owned(),
            (kind, "") => kind.to_owned(),
            (kind, signal) => format!("{kind} ({signal})"),
        },
        meaning: if signal == "SIGKILL" {
            "the system stopped it".to_owned()
        } else {
            known.meaning
        },
        address: at.filter(|_| number == 1),
        impossible: detail.contains("GP fault"),
        access: None,
        message: (!message.is_empty()).then(|| message.join("\n")),
    }
}

/// Reads the newer format: one line of JSON about the report, then the report itself as JSON.
pub fn ips<'h>(source: Source<'h>, report: &str) -> PackResult<Report<'h>> {
    let body = report.split_once('\n').map_or(report, |(_, rest)| rest);
    let body: Value = serde_json::from_str(body)
        .or_else(|_| serde_json::from_str(report))
        .map_err(|_| broken("it is not complete"))?;
    let modules: Vec<Module> = list(&body, "/usedImages")
        .iter()
        .take(MOST_MODULES)
        .map(|image| Module {
            path: text(image, "/path")
                .or_else(|| text(image, "/name"))
                .unwrap_or_default()
                .to_owned(),
            base: number(image, "/base").unwrap_or(0),
            size: number(image, "/size").unwrap_or(0),
            ids: text(image, "/uuid").map(plain_id).into_iter().collect(),
            debug_file: None,
        })
        .collect();
    let mut crashed = number(&body, "/faultingThread").and_then(|at| usize::try_from(at).ok());
    let mut threads = Vec::new();
    for (at, thread) in list(&body, "/threads")
        .iter()
        .take(MOST_THREADS)
        .enumerate()
    {
        if thread.pointer("/triggered") == Some(&Value::Bool(true)) {
            crashed = crashed.or(Some(at));
        }
        let listed = list(thread, "/frames")
            .iter()
            .take(MOST_FRAMES)
            .map(|frame| {
                let module = number(frame, "/imageIndex").and_then(|at| usize::try_from(at).ok());
                let base = module
                    .and_then(|at| modules.get(at))
                    .map_or(0, |module| module.base);
                Listed {
                    address: base.saturating_add(number(frame, "/imageOffset").unwrap_or(0)),
                    function: text(frame, "/symbol").map(str::to_owned),
                    file: text(frame, "/sourceFile").map(str::to_owned),
                    line: number(frame, "/sourceLine").and_then(|line| u32::try_from(line).ok()),
                }
            })
            .collect();
        threads.push(Thread {
            id: at as u64,
            name: text(thread, "/name")
                .or_else(|| text(thread, "/queue"))
                .map(str::to_owned),
            registers: Registers::default(),
            listed,
        });
    }
    if threads.is_empty() {
        return Err(broken("it lists no threads"));
    }
    let mut message = Vec::new();
    if let Some(Value::Object(told)) = body.pointer("/asi") {
        for lines in told.values() {
            message.extend(
                list(lines, "")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
        }
    }
    message.extend(text(&body, "/termination/indicator").map(str::to_owned));
    let detail = text(&body, "/exception/subtype")
        .or_else(|| text(&body, "/exception/message"))
        .unwrap_or_default();
    let train = text(&body, "/osVersion/train");
    Ok(Report {
        format: "apple",
        system: train.map_or(System::Unknown, system),
        processor: text(&body, "/cpuType").map_or(Processor::Unknown, processor),
        system_version: train.map(str::to_owned),
        program: text(&body, "/procName").map(str::to_owned),
        crashed: crashed.filter(|at| *at < threads.len()).unwrap_or(0),
        reason: reason(
            text(&body, "/exception/type").unwrap_or_default(),
            text(&body, "/exception/signal").unwrap_or_default(),
            detail,
            &message,
        ),
        modules,
        threads,
        memory: Memory::new(source, Vec::new()),
    })
}

fn hexadecimal(word: &str) -> Option<u64> {
    u64::from_str_radix(word.strip_prefix("0x")?, 16).ok()
}

/// `0x104a00000 - 0x104a07fff Shop arm64 <uuid> /path`, also with a `+` and a version.
fn image(line: &str) -> Option<Module> {
    let mut words = line.split_whitespace();
    let base = hexadecimal(words.next()?)?;
    if words.next()? != "-" {
        return None;
    }
    let end = hexadecimal(words.next()?)?;
    let (_, rest) = line.split_once('<')?;
    let (id, path) = rest.split_once('>')?;
    Some(Module {
        path: path.trim().to_owned(),
        base,
        size: end.saturating_sub(base).saturating_add(1),
        ids: vec![plain_id(id)],
        debug_file: None,
    })
}

/// `0   Shop   0x0000000104a03f10 total + 32 (Order.swift:12)` or `... 0x104a00000 + 16144`.
fn frame(line: &str) -> Option<Listed> {
    let at = line
        .match_indices("0x")
        .map(|(at, _)| at)
        .find(|at| line[..*at].ends_with([' ', '\t']))?;
    line.split_whitespace().next()?.parse::<u32>().ok()?;
    let (address, rest) = line.get(at..)?.split_once(' ')?;
    let address = hexadecimal(address)?;
    let rest = rest.trim();
    let (name, tail) = rest.rsplit_once(" + ").unwrap_or((rest, ""));
    let place = tail
        .split_once('(')
        .and_then(|(_, place)| place.strip_suffix(')'))
        .and_then(|place| place.rsplit_once(':'));
    Some(Listed {
        address,
        function: Some(name)
            .filter(|name| !name.starts_with("0x") && !name.is_empty())
            .map(str::to_owned),
        file: place.map(|(file, _)| file.to_owned()),
        line: place.and_then(|(_, line)| line.parse().ok()),
    })
}

fn after<'t>(report: &'t str, name: &str) -> Option<&'t str> {
    report
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .map(str::trim)
}

/// Reads the older format, which is text for people.
pub fn crash<'h>(source: Source<'h>, report: &str) -> PackResult<Report<'h>> {
    let modules: Vec<Module> = report
        .split_once("Binary Images:")
        .map_or("", |(_, images)| images)
        .lines()
        .filter_map(image)
        .take(MOST_MODULES)
        .collect();
    let mut threads: Vec<Thread> = Vec::new();
    let mut crashed = 0;
    let mut name = None;
    for line in report.lines() {
        if line.starts_with("Binary Images:") || line.contains("Thread State") {
            break;
        }
        if let Some(rest) = line.strip_prefix("Thread ") {
            let digits = rest
                .find(|letter: char| !letter.is_ascii_digit())
                .unwrap_or(rest.len());
            let (id, rest) = rest.split_at(digits);
            let Ok(id) = id.parse::<u64>() else { continue };
            if let Some(given) = rest.strip_prefix(" name:") {
                name = Some(given.trim().to_owned());
            } else if let Some((kind, queue)) = rest.split_once(':') {
                if kind == " Crashed" {
                    crashed = threads.len();
                }
                let queue = queue.trim().trim_start_matches("Dispatch queue:").trim();
                threads.push(Thread {
                    id,
                    name: name
                        .take()
                        .or_else(|| (!queue.is_empty()).then(|| queue.to_owned())),
                    ..Thread::default()
                });
            }
        } else if let (Some(thread), Some(frame)) = (threads.last_mut(), frame(line)) {
            if thread.listed.len() < MOST_FRAMES {
                thread.listed.push(frame);
            }
        }
    }
    if threads.is_empty() {
        return Err(broken("it lists no threads"));
    }
    let kind = after(report, "Exception Type").unwrap_or_default();
    let (kind, signal) = kind.split_once('(').unwrap_or((kind, ""));
    let detail = after(report, "Exception Codes")
        .or_else(|| after(report, "Exception Subtype"))
        .unwrap_or_default();
    let message: Vec<String> = report
        .split_once("Application Specific Information:\n")
        .map(|(_, rest)| {
            rest.lines()
                .take_while(|line| !line.trim().is_empty())
                .take(20)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let version = after(report, "OS Version");
    Ok(Report {
        format: "apple",
        system: version.map_or(System::Unknown, system),
        processor: after(report, "Code Type").map_or(Processor::Unknown, processor),
        system_version: version
            .and_then(|version| version.split(" (").next())
            .map(str::to_owned),
        program: after(report, "Process")
            .and_then(|program| program.split(" [").next())
            .map(str::to_owned),
        modules,
        threads,
        crashed,
        reason: reason(kind.trim(), signal.trim_end_matches(')'), detail, &message),
        memory: Memory::new(source, Vec::new()),
    })
}
