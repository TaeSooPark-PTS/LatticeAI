//! Languages that print their own stack: Python, Java, JavaScript, Go, .NET, Ruby and PHP.

use crate::pattern::{frame, frames, part, Pattern};
use crate::{Frame, Language, Role, Trace};

type Found = Option<(Vec<Trace>, usize)>;

static PYTHON_FRAME: Pattern =
    Pattern::new(r#"^\s*(\| )?\s*File "(?P<file>[^"]*)", line (?P<line>\d+)(,? in (?P<fn>.+))?$"#);
static PYTHON_ERROR: Pattern =
    Pattern::new(r"^\s*(\| )?(?P<kind>[^\W\d][\w.]*)(: (?P<message>.*)|:?)$");

/// `Traceback (most recent call last):` with its frames and the error under them.
pub fn python(lines: &[&str]) -> Found {
    let head = lines.first()?;
    if !head.ends_with("Traceback (most recent call last):") {
        return None;
    }
    let indent = head.chars().take_while(|letter| *letter == ' ').count();
    let mut inside = Vec::new();
    let mut at = 1;
    let error = loop {
        let line = lines.get(at)?;
        if let Some(found) = PYTHON_FRAME.captures(line) {
            inside.push(frame(&found));
        } else if !line.trim().is_empty()
            && line.chars().take_while(|letter| *letter == ' ').count() <= indent
        {
            break PYTHON_ERROR.captures(line);
        }
        at += 1;
        if at > 20_000 {
            return None;
        }
    };
    let Some(error) = error else {
        return Some((Vec::new(), at));
    };
    at += 1;
    let mut message = part(&error, "message").to_owned();
    while let Some(more) = lines.get(at).filter(|line| {
        !line.trim().is_empty() && !line.contains("Traceback (most recent") && message.len() < 1_000
    }) {
        message.push('\n');
        message.push_str(more);
        at += 1;
    }
    let kind = part(&error, "kind");
    let kind = kind.rsplit('.').next().unwrap_or(kind);
    let mut trace = Trace::new(Language::Python, kind, &message);
    inside.reverse();
    trace.frames = inside;
    let next = lines.iter().skip(at).take(3);
    if next.into_iter().any(|line| {
        line.contains("The above exception was the direct cause")
            || line.contains("During handling of the above exception")
    }) {
        trace.role = Role::Cause;
    }
    Some((vec![trace], at))
}

/// `Fatal Python error:` from the interpreter itself. The innermost call comes first here.
pub fn python_fatal(lines: &[&str]) -> Found {
    static THREAD: Pattern = Pattern::new(
        r"^(?P<current>Current thread|Thread) (?P<id>0x[0-9a-f]+).*most recent call first",
    );
    let message = lines.first()?.strip_prefix("Fatal Python error: ")?;
    let mut found = Vec::new();
    let mut at = 1;
    while at < lines.len().min(5_000) {
        let line = lines.get(at)?;
        let Some(thread) = THREAD.captures(line) else {
            if found.is_empty() || line.trim().is_empty() {
                at += 1;
                continue;
            }
            break;
        };
        let (inside, used) = frames(lines.get(at + 1..)?, &PYTHON_FRAME, |_| false);
        let mut trace = Trace::new(Language::Python, message, "");
        trace.frames = inside;
        if part(&thread, "current") != "Current thread" {
            trace.role = Role::Context;
        }
        found.push(trace);
        at += used + 1;
    }
    if found.is_empty() {
        return Some((vec![Trace::new(Language::Python, message, "")], 1));
    }
    Some((found, at))
}

static JAVA_FRAME: Pattern = Pattern::new(
    r"^\s*at (?P<module>[\w.@-]+/)*(?P<fn>[\w.$<>/-]+)\((?P<file>[^():]*?)(:(?P<line>\d+))?\)( ~?\[.*\])?$",
);

/// Java, Kotlin and Scala, with every `Caused by`.
pub fn java(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r#"^\s*(?P<start>Exception in thread "(?P<thread>[^"]*)" |Caused by: |Suppressed: )?(.*?\s)??(?P<kind>([^\W\d][\w]*\.)+[^\W\d][\w$]*)(: (?P<message>.*))?$"#,
    );
    fn more(line: &str) -> bool {
        line.trim_start().starts_with("... ")
    }
    let mut found: Vec<Trace> = Vec::new();
    let mut at = 0;
    while let Some(head) = lines.get(at).and_then(|line| HEAD.captures(line)) {
        let start = part(&head, "start").trim();
        if at > 0 && start.is_empty() {
            break;
        }
        let first = lines
            .iter()
            .skip(at + 1)
            .take(10)
            .position(|line| JAVA_FRAME.matches(line))
            .map(|ahead| at + 1 + ahead);
        let Some(first) = first else { break };
        let mut message = part(&head, "message").to_owned();
        for line in lines.get(at + 1..first)? {
            message.push('\n');
            message.push_str(line);
        }
        let (mut inside, used) = frames(lines.get(first..)?, &JAVA_FRAME, more);
        for frame in &mut inside {
            if matches!(
                frame.file.as_deref(),
                Some("Unknown Source" | "Native Method")
            ) {
                frame.file = None;
                frame.own = false;
            }
        }
        let kind = part(&head, "kind");
        let mut trace = Trace::new(
            Language::Java,
            kind.rsplit('.').next().unwrap_or(kind),
            &message,
        );
        trace.frames = inside;
        let thread = part(&head, "thread");
        trace.thread = (!thread.is_empty()).then(|| thread.to_owned());
        trace.role = match start {
            "Caused by:" => Role::Cause,
            "Suppressed:" => Role::Context,
            _ => Role::Crash,
        };
        found.push(trace);
        at = first + used;
        while lines.get(at).is_some_and(|line| more(line)) {
            at += 1;
        }
    }
    (!found.is_empty()).then_some((found, at))
}

pub fn dotnet(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^\s*(?P<start>Unhandled exception\. |Unhandled Exception: | ---> )?(?P<kind>([A-Za-z_]\w*\.)+[A-Za-z_]\w*(Exception|Error))(: (?P<message>.*))?$",
    );
    static FRAME: Pattern = Pattern::new(
        r"^\s+at (?P<fn>[^()]+)\([^()]*(\([^()]*\)[^()]*)*\)( in (?P<file>.+):line (?P<line>\d+))?\s*$",
    );
    let head = HEAD.captures(lines.first()?)?;
    let first = lines
        .iter()
        .skip(1)
        .take(10)
        .position(|line| FRAME.matches(line))?
        + 1;
    if JAVA_FRAME.matches(lines.get(first)?) {
        return None;
    }
    let (inside, used) = frames(lines.get(first..)?, &FRAME, |line| {
        line.contains("--- End of ")
    });
    if !inside.iter().any(|frame| {
        frame.file.is_some()
            || frame
                .function
                .as_deref()
                .is_some_and(|name| name.contains('.'))
    }) {
        return None;
    }
    let kind = part(&head, "kind");
    let mut trace = Trace::new(
        Language::Dotnet,
        kind.rsplit('.').next().unwrap_or(kind),
        part(&head, "message"),
    );
    trace.frames = inside;
    Some((vec![trace], first + used))
}

pub fn javascript(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^\s*(\[cause\]: )?((?P<uncaught>Uncaught) )?(\(in promise\) )?(?P<kind>[^\W\d][\w$]*(Error|Exception|Rejection|Error \[\w+\]))(: (?P<message>.*))?$",
    );
    static FRAME: Pattern = Pattern::new(
        r"^\s+at (async )?((new )?(?P<fn>[^()]*(\[as [^\]]*\])?) \()?(?P<file>(file://|https?://|node:|webpack:|[A-Za-z]:[\\/])?[^:()]*(:\d+/[^:()]*)?)(:(?P<line>\d+)(:(?P<column>\d+))?)?\)?( \{)?$",
    );
    static FIREFOX: Pattern = Pattern::new(
        r"^\s*(?P<fn>[^@\s]*)@(?P<file>(https?|file)://.+?):(?P<line>\d+):(?P<column>\d+)$",
    );
    static PLACE: Pattern =
        Pattern::new(r"^(?P<file>(file://|[A-Za-z]:[\\/])?[^:]*\.[cm]?[jt]sx?):(?P<line>\d+)$");
    let ahead = lines.iter().take(12).position(|line| HEAD.matches(line));
    let place = PLACE.captures(lines.first()?);
    let head_at = match (&place, ahead) {
        (_, Some(0)) => 0,
        (Some(_), Some(at)) => at,
        _ => return None,
    };
    let head = HEAD.captures(lines.get(head_at)?)?;
    let first = lines
        .iter()
        .skip(head_at + 1)
        .take(30)
        .position(|line| FRAME.matches(line) || FIREFOX.matches(line))
        .map(|ahead| head_at + 1 + ahead);
    let (mut inside, end, extra) = match first {
        Some(first) => {
            let rest = lines.get(first..)?;
            let shape = if FIREFOX.matches(lines.get(first)?) {
                &FIREFOX
            } else {
                &FRAME
            };
            let (inside, used) = frames(rest, shape, |_| false);
            (inside, first + used, lines.get(head_at + 1..first)?)
        }
        None if place.is_some() => (Vec::new(), head_at + 1, [].as_slice()),
        None => return None,
    };
    if inside.iter().all(|frame| !frame.own) {
        if let Some(place) = place {
            inside.insert(0, frame(&place));
        }
    }
    let mut message = part(&head, "message").to_owned();
    for line in extra {
        message.push('\n');
        message.push_str(line);
    }
    let mut trace = Trace::new(Language::Javascript, part(&head, "kind"), &message);
    if lines.get(head_at)?.trim_start().starts_with("[cause]") {
        trace.role = Role::Cause;
    }
    trace.frames = inside;
    Some((vec![trace], end))
}

/// A Go panic or a fatal error, with every goroutine that was printed.
pub fn go(lines: &[&str]) -> Found {
    static ROUTINE: Pattern =
        Pattern::new(r"^goroutine (?P<id>\d+)( gp=\S+ m=\S+( mp=\S+)?)? \[(?P<state>[^\]]*)\]:$");
    static CALL: Pattern =
        Pattern::new(r"^(created by )?(?P<fn>[^\s(][^\s]*?)(\([^()]*\))?( in goroutine \d+)?$");
    static PLACE: Pattern = Pattern::new(r"^\t(?P<file>.+):(?P<line>\d+)( \+0x[0-9a-f]+)?$");
    let head = lines.first()?;
    let (kind, message) = if let Some(message) = head.strip_prefix("panic: ") {
        ("panic", message)
    } else {
        ("fatal error", head.strip_prefix("fatal error: ")?)
    };
    let mut at = lines
        .iter()
        .take(60)
        .position(|line| ROUTINE.matches(line))?;
    let mut found: Vec<Trace> = Vec::new();
    while let Some(routine) = lines.get(at).and_then(|line| ROUTINE.captures(line)) {
        let mut trace = Trace::new(Language::Go, kind, message);
        trace.thread = Some(format!("goroutine {}", part(&routine, "id")));
        if !found.is_empty() {
            trace.role = Role::Context;
            trace.message = part(&routine, "state").to_owned();
        }
        at += 1;
        while let Some(call) = lines.get(at).filter(|line| !line.starts_with('\t')) {
            let Some(call) = CALL.captures(call) else {
                break;
            };
            let Some(place) = lines.get(at + 1).and_then(|line| PLACE.captures(line)) else {
                break;
            };
            let mut inside = frame(&place);
            let name = part(&call, "fn");
            inside.own &= crate::is_own_function(name) && name != "panic";
            inside.function = Some(name.to_owned());
            trace.frames.push(inside);
            at += 2;
        }
        found.push(trace);
        while lines.get(at).is_some_and(|line| line.is_empty()) {
            at += 1;
        }
    }
    Some((found, at))
}

pub fn ruby(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"^(?P<file>[^\s:][^:]*):(?P<line>\d+):in [`'](?P<fn>[^']*)': (?P<message>.*) \((?P<kind>[A-Z][\w:]*)\)$",
    );
    static FRAME: Pattern =
        Pattern::new(r"^\s*(\d+: )?from (?P<file>[^:]+):(?P<line>\d+):in [`'](?P<fn>[^']*)'$");
    let head = HEAD.captures(lines.first()?)?;
    let (rest, used) = frames(lines.get(1..)?, &FRAME, |_| false);
    let mut trace = Trace::new(Language::Ruby, part(&head, "kind"), part(&head, "message"));
    trace.frames = vec![frame(&head)];
    trace.frames.extend(rest);
    Some((vec![trace], used + 1))
}

pub fn php(lines: &[&str]) -> Found {
    static HEAD: Pattern = Pattern::new(
        r"(PHP )?Fatal error:\s+Uncaught (?P<kind>[\w\\]+): (?P<message>.*) in (?P<file>.+):(?P<line>\d+)$",
    );
    static FRAME: Pattern = Pattern::new(
        r"^#\d+ ((?P<file>.+)\((?P<line>\d+)\)|\[internal function\]): (?P<fn>[^(]+)\(",
    );
    let head = HEAD.captures(lines.first()?)?;
    let start = 1 + usize::from(
        lines
            .get(1)
            .is_some_and(|line| line.starts_with("Stack trace")),
    );
    let (calls, used) = frames(lines.get(start..)?, &FRAME, |_| false);
    let mut trace = Trace::new(Language::Php, part(&head, "kind"), part(&head, "message"));
    let mut top = frame(&head);
    let mut inside: Vec<Frame> = Vec::new();
    for call in calls {
        top.function.clone_from(&call.function);
        inside.push(top);
        top = Frame {
            function: None,
            ..call
        };
    }
    inside.push(top);
    trace.frames = inside;
    Some((vec![trace], start + used))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_patterns_are_valid() {
        assert!(PYTHON_FRAME.is_valid());
        assert!(PYTHON_ERROR.is_valid());
        assert!(JAVA_FRAME.is_valid());
    }
}
