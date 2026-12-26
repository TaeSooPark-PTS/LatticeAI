//! Puts the lines of a log together to records. A stack trace or a key takes many lines, and the
//! runtime of a container wraps every line once more.

use std::borrow::Cow;

use lattice_pack_sdk::PackResult;
use serde_json::Value;

use crate::clock::Clock;
use crate::level;
use crate::record::{self, Record};

/// A record of more lines or bytes is cut into several.
const MOST_LINES: usize = 5_000;
const MOST_BYTES: usize = 512 * 1024;

/// What the lines before let expect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Nothing,
    /// Everything up to the first line that is not indented.
    Python,
    /// Everything up to the next time.
    Go,
    /// The message of a panic.
    Rust,
    /// Everything up to the error.
    Node,
    /// Everything up to the end of a key.
    Key,
}

/// Takes the number of the first line of a record and the record.
pub type EachRecord<'a> = dyn FnMut(u64, Record) -> PackResult<()> + 'a;

pub struct Joiner {
    clock: Clock,
    text: String,
    first: u64,
    lines: usize,
    blank: usize,
    outer: u64,
    stamped: bool,
    unfinished: bool,
    open: Open,
    /// Lines that look like JSON and are not.
    pub damaged: u64,
}

/// Lines that go on with a stack trace although they are not indented.
const GOES_ON: [&str; 13] = [
    "Caused by: ",
    "Suppressed: ",
    "During handling of the above exception",
    "The above exception was",
    "Traceback (most recent call last)",
    "Node.js v",
    "exit status ",
    "note: ",
    "stack backtrace:",
    "... ",
    "--- End of ",
    "goroutine ",
    "created by ",
];

impl Joiner {
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            text: String::new(),
            first: 0,
            lines: 0,
            blank: 0,
            outer: 0,
            stamped: false,
            unfinished: false,
            open: Open::Nothing,
            damaged: 0,
        }
    }

    pub fn push(&mut self, line: &str, number: u64, each: &mut EachRecord<'_>) -> PackResult<()> {
        let line = line.trim_end_matches('\r');
        if let Some((time, inner, whole)) = container(line, self.clock) {
            if self.unfinished {
                self.text.push_str(&inner);
                self.unfinished = !whole;
                return Ok(());
            }
            self.add(&inner, number, time, each)?;
            self.unfinished = !whole && !self.text.is_empty();
            return Ok(());
        }
        self.unfinished = false;
        self.add(line, number, 0, each)
    }

    fn add(
        &mut self,
        line: &str,
        number: u64,
        outer: u64,
        each: &mut EachRecord<'_>,
    ) -> PackResult<()> {
        if line.trim().is_empty() {
            self.blank += 1;
            return Ok(());
        }
        if line.starts_with('{') && self.open != Open::Key {
            match serde_json::from_str::<Value>(line) {
                Ok(value) => {
                    self.finish(each)?;
                    let mut record = record::from_json(value, self.clock);
                    if record.log.time == 0 {
                        record.log.time = outer;
                    }
                    return each(number, record);
                }
                Err(_) => self.damaged += u64::from(line.len() > 1 && !self.goes_on(line)),
            }
        }
        if self.goes_on(line) {
            for _ in 0..=self.blank.min(2) {
                self.text.push('\n');
            }
            self.text.push_str(line);
        } else {
            self.finish(each)?;
            self.first = number;
            self.outer = outer;
            self.stamped = self.clock.read(line).is_some();
            self.text.push_str(line);
        }
        self.blank = 0;
        self.lines += 1;
        self.expect(line);
        Ok(())
    }

    fn goes_on(&self, line: &str) -> bool {
        if self.text.is_empty() || self.lines >= MOST_LINES || self.text.len() >= MOST_BYTES {
            return false;
        }
        if self.open == Open::Key {
            return true;
        }
        if self.clock.read(line).is_some() || (line.starts_with('<') && record::is_syslog(line)) {
            return false;
        }
        if self.open != Open::Nothing || line.starts_with([' ', '\t']) {
            return true;
        }
        if GOES_ON.iter().any(|start| line.starts_with(start)) {
            return true;
        }
        let starts = matches!(level::in_front(line), Some((_, Some(_))))
            || line.contains("] \"")
            || record::pairs(line).is_some();
        self.stamped && !starts
    }

    fn expect(&mut self, line: &str) {
        let plain = line.trim_end();
        let begins = plain.contains("PRIVATE KEY") && plain.contains("-----BEGIN ");
        self.open = if self.open == Open::Key || begins {
            if plain.contains("-----END ") {
                Open::Nothing
            } else {
                Open::Key
            }
        } else if plain.contains("Traceback (most recent call last)") {
            Open::Python
        } else if ["panic: ", "goroutine ", "fatal error: "]
            .iter()
            .any(|start| plain.starts_with(start))
        {
            Open::Go
        } else if plain.contains("thread '") && plain.contains("panicked at") {
            Open::Rust
        } else if plain.ends_with('^') && plain.trim().bytes().all(|byte| b"^~ ".contains(&byte)) {
            match self.open {
                Open::Python => Open::Python,
                _ => Open::Node,
            }
        } else {
            match self.open {
                Open::Python if line.starts_with([' ', '\t']) => Open::Python,
                Open::Node if !plain.contains("Error") => Open::Node,
                Open::Go => Open::Go,
                _ => Open::Nothing,
            }
        };
    }

    /// Gives out what is left.
    pub fn finish(&mut self, each: &mut EachRecord<'_>) -> PackResult<()> {
        self.blank = 0;
        self.lines = 0;
        self.open = Open::Nothing;
        self.unfinished = false;
        if self.text.is_empty() {
            return Ok(());
        }
        let mut record = record::from_text(&self.text, self.clock);
        self.text.clear();
        if record.log.time == 0 {
            record.log.time = self.outer;
        }
        each(self.first, record)
    }
}

/// The time, the text and whether it is a whole line, when a container runtime wrote it.
fn container(line: &str, clock: Clock) -> Option<(u64, Cow<'_, str>, bool)> {
    if line.starts_with("{\"log\":") {
        let value: Value = serde_json::from_str(line).ok()?;
        let fields = value.as_object()?;
        let text = fields.get("log")?.as_str()?;
        if !fields.contains_key("stream") {
            return None;
        }
        let time = fields.get("time")?.as_str()?;
        let whole = text.ends_with('\n');
        return Some((
            clock.whole(time)?,
            text.trim_end_matches(['\n', '\r']).to_string().into(),
            whole,
        ));
    }
    let (time, rest) = line.split_once(' ')?;
    let rest = rest
        .strip_prefix("stdout ")
        .or_else(|| rest.strip_prefix("stderr "))?;
    let (tag, text) = rest.split_once(' ').unwrap_or((rest, ""));
    let whole = match tag {
        "F" => true,
        "P" => false,
        _ => return None,
    };
    Some((clock.whole(time)?, text.into(), whole))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bodies(text: &str) -> Vec<(u64, u8, String)> {
        let clock = Clock {
            now_ms: 1_798_761_600_000,
            offset_minutes: 540,
        };
        let mut found = Vec::new();
        let mut each = |line: u64, record: Record| {
            found.push((line, record.log.severity, record.log.body.to_string()));
            Ok(())
        };
        let mut joiner = Joiner::new(clock);
        let done = text
            .lines()
            .zip(1..)
            .try_for_each(|(line, number)| joiner.push(line, number, &mut each))
            .and_then(|()| joiner.finish(&mut each));
        assert!(done.is_ok());
        found
    }

    #[test]
    fn a_stack_trace_is_one_record() {
        let python = "2024-01-02 03:04:05,678 ERROR app: failed\nTraceback (most recent call last):\n  File \"/app/a.py\", line 3, in go\n    boom()\nValueError: no\n\nDuring handling of the above exception, another exception occurred:\n\nTraceback (most recent call last):\n  File \"/app/b.py\", line 9, in run\n    go()\nRuntimeError: late\n2024-01-02 03:04:06,000 INFO app: next";
        let found = bodies(python);
        assert_eq!(found.len(), 2);
        assert!(found[0].2.ends_with("RuntimeError: late"));
        assert_eq!((found[1].0, found[1].1), (13, 9));

        let plain = "starting\nTraceback (most recent call last):\n  File \"a.py\", line 1, in <module>\n    1/0\n    ~^~\nZeroDivisionError: division by zero\nstopping";
        assert_eq!(
            bodies(plain)
                .iter()
                .map(|found| found.0)
                .collect::<Vec<_>>(),
            [1, 7]
        );

        for (one, lines) in [
            ("Exception in thread \"main\" java.lang.Error: x\n\tat a.B.c(B.java:1)\nCaused by: java.io.IOException: y\n\tat a.D.e(D.java:2)\n\t... 3 more", 5),
            ("panic: runtime error: index out of range\n\ngoroutine 1 [running]:\nmain.run(0x1)\n\t/src/main.go:7 +0x1d\nmain.main()\n\t/src/main.go:3 +0x20\nexit status 2", 8),
            ("thread 'main' panicked at src/main.rs:4:5:\nindex out of bounds\nnote: run with `RUST_BACKTRACE=1`", 3),
            ("/app/index.js:10\n    throw new Error('x')\n    ^\n\nError: x\n    at run (/app/index.js:10:11)\n\nNode.js v20.1.0", 8),
        ] {
            assert_eq!(one.lines().count(), lines);
            let found = bodies(&format!("{one}\n2024-01-02T03:04:05Z next"));
            assert_eq!(found.len(), 2, "{found:?}");
        }
    }

    #[test]
    fn a_container_wraps_lines() {
        let kubernetes = "2024-01-02T03:04:05.1Z stdout P one \n2024-01-02T03:04:05.2Z stdout F half\n2024-01-02T03:04:06Z stderr F ERROR two\n2024-01-02T03:04:07Z stdout F {\"level\":\"warn\",\"msg\":\"three\"}";
        assert_eq!(
            bodies(kubernetes),
            [
                (1, 0, "one half".to_string()),
                (3, 17, "two".to_string()),
                (4, 13, "three".to_string())
            ]
        );
        let docker = "{\"log\":\"Traceback (most recent call last):\\n\",\"stream\":\"stderr\",\"time\":\"2024-01-02T03:04:05Z\"}\n{\"log\":\"  File \\\"a.py\\\", line 1, in f\\n\",\"stream\":\"stderr\",\"time\":\"2024-01-02T03:04:05Z\"}\n{\"log\":\"KeyError: 'x'\\n\",\"stream\":\"stderr\",\"time\":\"2024-01-02T03:04:05Z\"}\n{\"log\":\"ok\\n\",\"stream\":\"stdout\",\"time\":\"2024-01-02T03:04:06Z\"}";
        assert_eq!(bodies(docker).len(), 2);
    }

    #[test]
    fn short_lines_stay_apart() {
        let text = "one\ntwo\nERROR three\n10.0.0.1 - - [10/Oct/2023:13:55:36 -0700] \"GET / HTTP/1.1\" 500 12\nlevel=info msg=\"it works\" n=3";
        let found = bodies(text);
        assert_eq!(
            found
                .iter()
                .map(|(_, level, text)| (*level, text.as_str()))
                .collect::<Vec<_>>(),
            [
                (0, "one"),
                (0, "two"),
                (17, "three"),
                (17, "GET / 500"),
                (9, "it works")
            ]
        );
    }
}
