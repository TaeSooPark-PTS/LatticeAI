//! Reads what programs print when they crash: Python, Java, Kotlin, JavaScript, Go, Rust, .NET,
//! Ruby, PHP, Swift, C and C++ with their sanitizers, and the stacks that gdb, lldb and Android
//! print.
//!
//! The crate only reads text. It opens no file and runs nothing.

mod managed;
mod pattern;
mod place;
mod system;

use serde::Serialize;

pub use place::{is_own_file, is_own_function};

/// Frames kept of one stack. An endless recursion prints thousands of equal ones.
pub const MOST_FRAMES: usize = 200;
const MOST_TRACES: usize = 50;
const LONGEST_MESSAGE: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Python,
    Java,
    Javascript,
    Go,
    Rust,
    Dotnet,
    Ruby,
    Php,
    Swift,
    /// C, C++ and everything else that a system debugger shows.
    Native,
}

/// What a trace is to the crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// What ended the program.
    Crash,
    /// An earlier error that led to it.
    Cause,
    /// Another thread, or where the memory came from.
    Context,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Frame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// The program or library that holds the code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// Whether this is code of the program itself, not of the language or a library.
    pub own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trace {
    pub language: Language,
    pub role: Role,
    /// For example `ZeroDivisionError`, `heap-buffer-overflow` or `SIGSEGV`.
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The innermost call comes first.
    pub frames: Vec<Frame>,
}

impl Trace {
    pub(crate) fn new(language: Language, kind: &str, message: &str) -> Self {
        Self {
            language,
            role: Role::Crash,
            kind: kind.trim().to_owned(),
            message: message.trim().chars().take(LONGEST_MESSAGE).collect(),
            thread: None,
            frames: Vec::new(),
        }
    }

    /// The innermost frame of the program's own code, or the innermost one with a file or a
    /// name that no runtime uses.
    pub fn top(&self) -> Option<&Frame> {
        self.frames
            .iter()
            .find(|frame| frame.own)
            .or_else(|| self.frames.iter().find(|frame| frame.file.is_some()))
            .or_else(|| {
                let named = |frame: &&Frame| frame.function.as_deref().is_some_and(is_own_function);
                self.frames.iter().find(named)
            })
            .or_else(|| self.frames.first())
    }

    /// A short text that stays the same when the same bug crashes again.
    pub fn signature(&self) -> String {
        match self.top().and_then(Frame::place) {
            Some(place) => format!("{} at {place}", self.kind),
            None => self.kind.clone(),
        }
    }

    fn is_empty(&self) -> bool {
        self.kind.is_empty() && self.frames.is_empty()
    }
}

impl Frame {
    /// File name and line, or the function when no file is known. Folders differ between
    /// computers, so they stay out.
    pub fn place(&self) -> Option<String> {
        let file = self
            .file
            .as_deref()
            .map(|file| file.rsplit(['/', '\\']).next().unwrap_or(file));
        match (file, self.line, &self.function) {
            (Some(file), Some(line), _) => Some(match self.column {
                Some(column) => format!("{file}:{line}:{column}"),
                None => format!("{file}:{line}"),
            }),
            (_, _, Some(function)) => Some(function.clone()),
            (Some(file), None, None) => Some(file.to_owned()),
            (None, _, None) => None,
        }
    }
}

/// One way to read a trace that starts at the first line it gets. Returns the lines it used.
type Reader = fn(&[&str]) -> Option<(Vec<Trace>, usize)>;

const READERS: &[Reader] = &[
    system::sanitizer,
    system::undefined,
    managed::python,
    managed::python_fatal,
    system::rust,
    managed::go,
    managed::dotnet,
    managed::java,
    managed::php,
    managed::javascript,
    managed::ruby,
    system::gdb,
    system::lldb,
    system::android,
    system::assertion,
    system::terminate,
    system::heap,
    system::swift,
];

/// Finds every crash message in the text, in the order they stand there.
pub fn read(text: &str) -> Vec<Trace> {
    let plain = pattern::without_colors(text);
    let lines: Vec<&str> = plain.lines().collect();
    let cut = pattern::without_prefix(&lines);
    let lines = cut.as_deref().unwrap_or(&lines);
    let mut found: Vec<Trace> = Vec::new();
    let mut at = 0;
    while at < lines.len() && found.len() < MOST_TRACES {
        let read = READERS
            .iter()
            .find_map(|reader| reader(lines.get(at..).unwrap_or_default()));
        let Some((traces, used)) = read else {
            at += 1;
            continue;
        };
        for mut trace in traces {
            trace.frames.truncate(MOST_FRAMES);
            if !trace.is_empty() && !found.contains(&trace) {
                found.push(trace);
            }
        }
        at += used.max(1);
    }
    found
}

/// The trace that says best why the program ended: the longest one of a system tool, or the last
/// one that a language printed.
pub fn main_crash(traces: &[Trace]) -> Option<&Trace> {
    let crashes = || traces.iter().filter(|trace| trace.role == Role::Crash);
    crashes()
        .filter(|trace| trace.language == Language::Native && !trace.frames.is_empty())
        .rev()
        .max_by_key(|trace| trace.frames.len())
        .or_else(|| crashes().rfind(|trace| !trace.frames.is_empty()))
        .or_else(|| crashes().next())
}
