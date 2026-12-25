//! Programs in machine code: sanitizers, Rust, Swift, the C library, and what debuggers print.

use crate::pattern::{frame, frames, part, Pattern};
use crate::{Language, Role, Trace};

type Found = Option<(Vec<Trace>, usize)>;

static SANITIZER_FRAME: Pattern = Pattern::new(
    r"^\s*#\d+ 0x[0-9a-f]+\s+(in (?P<fn>.+?)( (?P<file>[^\s()][^()]*?)(:(?P<line>\d+)(:(?P<column>\d+))?)?)?\s*)?(\((?P<module>[^()]*?)(\+0x[0-9a-f]+)?\))?( \(BuildId: \w+\))?$",
);

/// Address, memory, thread and leak sanitizers. Their extra stacks say where memory came from.
pub fn sanitizer(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^(==\d+==\s?ERROR: |==\d+==WARNING: |WARNING: )(?P<tool>\w+Sanitizer): (?P<rest>.*)$",
    );
    static EXTRA: Pattern = Pattern::new(
        r"^\s*((?P<title>freed by|previously allocated by|allocated by|Previous (write|read)|Location is|Direct leak|Indirect leak|Uninitialized value|Thread T\d+ .*created).*)$",
    );
    let head = HEAD.captures(lines.first()?)?;
    let rest = part(&head, "rest");
    let kind = kind_of(rest);
    let mut crash = Trace::new(Language::Native, &kind, rest);
    let mut found = Vec::new();
    let mut at = 1;
    let mut open = true;
    while let Some(line) = lines.get(at) {
        if line.starts_with("SUMMARY: ") {
            at += 1;
            break;
        }
        if at > 5_000 || (at > 1 && HEAD.matches(line)) {
            break;
        }
        if let Some(extra) = EXTRA.captures(line) {
            let mut trace = Trace::new(Language::Native, part(&extra, "title"), line);
            trace.role = Role::Context;
            found.push(trace);
            open = false;
        }
        let (inside, used) = frames(lines.get(at..)?, &SANITIZER_FRAME, |_| false);
        if used == 0 {
            at += 1;
            continue;
        }
        at += used;
        if open {
            crash.frames = inside;
            open = false;
        } else if let Some(last) = found.last_mut().filter(|last| last.frames.is_empty()) {
            last.frames = inside;
        }
    }
    found.insert(0, crash);
    Some((found, at))
}

fn kind_of(rest: &str) -> String {
    let rest = rest
        .strip_prefix("attempting ")
        .or_else(|| rest.strip_prefix("detected "))
        .unwrap_or(rest);
    if rest.starts_with("requested allocation size") {
        return "allocation-size-too-big".to_owned();
    }
    let words: Vec<&str> = rest
        .split_whitespace()
        .take_while(|word| !matches!(*word, "on" | "in" | "(pid=" | "of" | "after"))
        .filter(|word| !word.starts_with('('))
        .collect();
    words.join(" ").trim_end_matches(':').to_owned()
}

/// `file:line:column: runtime error:` from the undefined behaviour sanitizer.
pub fn undefined(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^(?P<file>[^:]+):(?P<line>\d+):(?P<column>\d+): runtime error: (?P<message>.*)$",
    );
    let head = HEAD.captures(lines.first()?)?;
    let message = part(&head, "message");
    let kind = message
        .split([':', ','])
        .next()
        .unwrap_or(message)
        .split_whitespace()
        .take_while(|word| {
            !word.starts_with(|letter: char| letter.is_ascii_digit() || letter == '-')
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut trace = Trace::new(Language::Native, &kind, message);
    let (inside, used) = frames(lines.get(1..)?, &SANITIZER_FRAME, |_| false);
    trace.frames = if inside.is_empty() {
        vec![frame(&head)]
    } else {
        inside
    };
    Some((vec![trace], used + 1))
}

/// A Rust panic. The frames of the panic machinery itself are left out.
pub fn rust(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"thread '(?P<thread>[^']*)' (\(\d+\) )?panicked at ('(?P<message>.*)', )?(?P<file>[^':]([^:]|:[\\/])*):(?P<line>\d+):(?P<column>\d+):?$",
    );
    static CALL: Pattern = Pattern::new(r"^\s*\d+: (0x[0-9a-f]+ - )?(?P<fn>.+)$");
    static PLACE: Pattern = Pattern::new(r"^\s+at (?P<file>.+?):(?P<line>\d+)(:(?P<column>\d+))?$");
    let head = HEAD.captures(lines.first()?)?;
    let mut message = part(&head, "message").to_owned();
    let mut at = 1;
    if message.is_empty() {
        while let Some(line) = lines.get(at).filter(|line| {
            !line.starts_with("note: ")
                && !line.starts_with("stack backtrace:")
                && !line.starts_with("thread '")
        }) {
            if at > 50 || (line.is_empty() && at > 1) {
                break;
            }
            if at > 1 {
                message.push('\n');
            }
            message.push_str(line);
            at += 1;
        }
    }
    let place = frame(&head);
    let mut trace = Trace::new(Language::Rust, "panic", &message);
    trace.thread = Some(part(&head, "thread").to_owned());
    if lines
        .get(at)
        .is_some_and(|line| line.starts_with("stack backtrace:"))
    {
        at += 1;
        while let Some(call) = lines.get(at).and_then(|line| CALL.captures(line)) {
            at += 1;
            let mut inside = crate::Frame {
                function: Some(part(&call, "fn").to_owned()),
                ..crate::Frame::default()
            };
            if let Some(found) = lines.get(at).and_then(|line| PLACE.captures(line)) {
                let known = frame(&found);
                inside.own = known.own && crate::is_own_function(part(&call, "fn"));
                inside.file = known.file;
                inside.line = known.line;
                inside.column = known.column;
                at += 1;
            }
            trace.frames.push(inside);
        }
    }
    let same = |inside: &crate::Frame| inside.line == place.line && inside.place() == place.place();
    match trace.frames.iter().position(same) {
        Some(first) => drop(trace.frames.drain(..first)),
        // WHY: a program without its debug file names no place in the stack, only in the message.
        None if !trace.frames.iter().any(|inside| inside.own) => trace.frames.insert(0, place),
        None => {}
    }
    Some((vec![trace], at))
}

static GDB_FRAME: Pattern = Pattern::new(
    r"^#\d+\s+(0x[0-9a-f]+ in )?(?P<fn>\S.*?) \(.*?\)( at (?P<file>.+?):(?P<line>\d+)| from (?P<module>.+))?$",
);

/// What gdb prints for `bt`, with the signal before it when there is one.
pub fn gdb(lines: &[&str]) -> Found {
    static SIGNAL: Pattern = Pattern::new(
        r"^(Program|Thread .*) (received|terminated with) signal (?P<kind>SIG\w+), (?P<message>.*?)\.?$",
    );
    let signal = SIGNAL.captures(lines.first()?);
    if signal.is_none() && !lines.first()?.starts_with("#0 ") {
        return None;
    }
    let first = lines
        .iter()
        .take(if signal.is_some() { 40 } else { 1 })
        .position(|line| GDB_FRAME.matches(line));
    let mut trace = match &signal {
        Some(signal) => Trace::new(
            Language::Native,
            part(signal, "kind"),
            part(signal, "message"),
        ),
        None => Trace::new(Language::Native, "", ""),
    };
    let Some(first) = first else {
        return signal.is_some().then(|| (vec![trace], 1));
    };
    let (inside, used) = frames(lines.get(first..)?, &GDB_FRAME, |_| false);
    trace.frames = inside;
    if signal.is_none() {
        trace.role = Role::Context;
    }
    Some((vec![trace], first + used))
}

pub fn lldb(lines: &[&str]) -> Found {
    static THREAD: Pattern = Pattern::new(
        r"^\s*\* thread #(?P<id>\d+).*stop reason = (signal )?(?P<kind>[\w ]+)(: | \(|$)(?P<message>.*)$",
    );
    static FRAME: Pattern = Pattern::new(
        r"^\s*\*? *frame #\d+: 0x[0-9a-f]+ (?P<module>[^`]+)`(?P<fn>[^(+]+?)(\(.*?\))?( \+ \d+)?( at (?P<file>[^:]+):(?P<line>\d+)(:(?P<column>\d+))?)?( \[.*\])*$",
    );
    let thread = THREAD.captures(lines.first()?)?;
    let (inside, used) = frames(lines.get(1..)?, &FRAME, |_| false);
    if inside.is_empty() {
        return None;
    }
    let message = part(&thread, "message");
    let message = match message.strip_suffix(')') {
        Some(inside) if !inside.contains('(') => inside,
        _ => message,
    };
    let mut trace = Trace::new(Language::Native, part(&thread, "kind"), message);
    trace.thread = Some(format!("thread {}", part(&thread, "id")));
    trace.frames = inside;
    Some((vec![trace], used + 1))
}

pub fn android(lines: &[&str]) -> Found {
    static SIGNAL: Pattern =
        Pattern::new(r"signal \d+ \((?P<kind>SIG\w+)\), code \S+ \((?P<message>[^)]*)\)");
    static FRAME: Pattern = Pattern::new(
        r"^.*#\d+ pc [0-9a-f]+\s+(?P<module>\S+)( \((offset 0x[0-9a-f]+|(?P<fn>.+?)(\+\d+)?)\))?( \(BuildId: \w+\))?$",
    );
    let signal = SIGNAL.captures(lines.first()?)?;
    let first = lines.iter().take(80).position(|line| FRAME.matches(line))?;
    let (mut inside, used) = frames(lines.get(first..)?, &FRAME, |_| false);
    for frame in &mut inside {
        frame.own = frame
            .module
            .as_deref()
            .is_some_and(|module| module.starts_with("/data/"));
    }
    let mut trace = Trace::new(
        Language::Native,
        part(&signal, "kind"),
        part(&signal, "message"),
    );
    trace.frames = inside;
    Some((vec![trace], first + used))
}

/// A failed `assert` of the C library, on Linux and on a Mac.
pub fn assertion(lines: &[&str]) -> Found {
    static LINUX: Pattern = Pattern::new(
        r"^(?P<module>[^:]+): (?P<file>[^:]+):(?P<line>\d+): (?P<fn>.+): Assertion `(?P<message>.*)' failed\.$",
    );
    static MAC: Pattern = Pattern::new(
        r"^Assertion failed: \((?P<message>.*)\), function (?P<fn>.+), file (?P<file>.+), line (?P<line>\d+)\.$",
    );
    let line = lines.first()?;
    let found = LINUX.captures(line).or_else(|| MAC.captures(line))?;
    let mut trace = Trace::new(
        Language::Native,
        "assertion failed",
        part(&found, "message"),
    );
    trace.frames = vec![frame(&found)];
    Some((vec![trace], 1))
}

pub fn terminate(lines: &[&str]) -> Found {
    static GNU: Pattern =
        Pattern::new(r"^terminate called after throwing an instance of '(?P<kind>.+)'$");
    static LLVM: Pattern = Pattern::new(
        r"terminating (due to|with) uncaught exception of type (?P<kind>[^:\s]([^:]|::)*)(: (?P<message>.*))?$",
    );
    let line = lines.first()?;
    if let Some(found) = GNU.captures(line) {
        let what = lines
            .get(1)
            .and_then(|line| line.trim_start().strip_prefix("what():"));
        let trace = Trace::new(Language::Native, part(&found, "kind"), what.unwrap_or(""));
        return Some((vec![trace], 1 + usize::from(what.is_some())));
    }
    let found = LLVM.captures(line)?;
    let trace = Trace::new(
        Language::Native,
        part(&found, "kind"),
        part(&found, "message"),
    );
    Some((vec![trace], 1))
}

/// What the C library says before it ends a program that broke its own memory.
pub fn heap(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^(\*\*\* (?P<star>(stack smashing|buffer overflow|bit out of range|longjmp causes)[^*]*?)( \*\*\*.*)?|(?P<plain>(malloc|free|realloc|calloc|munmap_chunk|corrupted|double free|malloc_consolidate|tcache)[\w ]*(\(\))?: ?.*|double free or corruption.*|corrupted (size|double).*))$",
    );
    let found = HEAD.captures(lines.first()?)?;
    let kind = [part(&found, "star"), part(&found, "plain")].concat();
    Some((vec![Trace::new(Language::Native, &kind, "")], 1))
}

pub fn swift(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^(?P<module>[^/\s:]+/)?(?P<file>[^\s:][^:]*\.swift):(?P<line>\d+): (?P<kind>Fatal error|Assertion failed|Precondition failed)(: (?P<message>.*))?$",
    );
    static OLD: Pattern = Pattern::new(
        r"^(?P<kind>Fatal error|Assertion failed|Precondition failed)(: (?P<message>.*))?: file (?P<file>.+), line (?P<line>\d+)$",
    );
    let line = lines.first()?;
    let found = HEAD.captures(line).or_else(|| OLD.captures(line))?;
    let mut trace = Trace::new(
        Language::Swift,
        part(&found, "kind"),
        part(&found, "message"),
    );
    trace.frames = vec![frame(&found)];
    Some((vec![trace], 1))
}
