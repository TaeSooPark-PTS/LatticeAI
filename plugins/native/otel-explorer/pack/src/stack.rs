//! Finds the frames in stack traces of common languages.

/// A place in a program that a stack trace names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Frame {
    pub file: String,
    pub line: u32,
    pub function: String,
    /// False for the runtime and for libraries.
    pub own: bool,
}

/// Parts of paths that belong to libraries and runtimes.
const FOREIGN: [&str; 25] = [
    "site-packages/",
    "dist-packages/",
    "/lib/python",
    "\\lib\\python",
    "<frozen ",
    "<string>",
    "<anonymous>",
    "node_modules/",
    "node:",
    "internal/",
    "/go/pkg/mod/",
    "/usr/local/go/",
    "/go/src/runtime/",
    "/usr/lib/go",
    ".cargo/registry/",
    "/rustc/",
    "/rustlib/",
    "/library/std/",
    "/vendor/",
    "/gems/",
    "/usr/lib/",
    "/usr/share/",
    "/_/src/",
    "/_work/",
    "webpack/bootstrap",
];

const FOREIGN_CODE: [&str; 28] = [
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "kotlin.",
    "kotlinx.",
    "scala.",
    "android.",
    "androidx.",
    "com.android.",
    "org.springframework.",
    "org.apache.",
    "org.hibernate.",
    "org.eclipse.",
    "io.netty.",
    "reactor.",
    "com.google.common.",
    "com.fasterxml.",
    "com.zaxxer.",
    "System.",
    "Microsoft.",
    "runtime.",
    "testing.",
    "net/http.",
    "std::",
    "core::",
    "rust_begin_unwind",
];

impl Frame {
    fn new(file: &str, line: &str, function: &str) -> Option<Self> {
        let file = file.trim().trim_start_matches("file://");
        let line = line.trim().parse().ok()?;
        let function = function.trim();
        if file.is_empty() || file.len() > 1_000 {
            return None;
        }
        // WHY: on Windows, paths are written with the other slash.
        let path = file.replace('\\', "/");
        let own = !FOREIGN.iter().any(|part| path.contains(part))
            && !FOREIGN_CODE.iter().any(|name| function.starts_with(name));
        Some(Self {
            file: path,
            line,
            function: function.chars().take(200).collect(),
            own,
        })
    }
}

/// `path:line:column` or `path:line`.
fn place(text: &str) -> Option<(&str, &str)> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let (rest, last) = text.rsplit_once(':')?;
    if !digits(last) {
        return None;
    }
    match rest.rsplit_once(':') {
        Some((path, line)) if digits(line) && !path.is_empty() => Some((path, line)),
        _ => Some((rest, last)),
    }
}

/// `File "a.py", line 3, in go`.
fn python(line: &str) -> Option<Frame> {
    let (file, rest) = line.strip_prefix("File \"")?.split_once("\", line ")?;
    let (number, function) = rest.split_once(", in ").unwrap_or((rest, ""));
    Frame::new(file, number, function)
}

/// `at run (/app/a.js:3:5)`, `at a.B.c(B.java:3)` and `at A.B(String c) in C:\a.cs:line 3`.
fn at(line: &str) -> Option<Frame> {
    let rest = line.strip_prefix("at ")?;
    if let Some((function, place)) = rest.rsplit_once(" in ") {
        if let Some((file, number)) = place.rsplit_once(":line ") {
            let function = function.split('(').next().unwrap_or(function);
            return Frame::new(file, number, function);
        }
    }
    let Some((function, inner)) = rest
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
    else {
        let rest = rest.strip_prefix("async ").unwrap_or(rest);
        let (file, number) = place(rest)?;
        return Frame::new(file, number, "");
    };
    let (file, number) = place(inner)?;
    let java = !function.ends_with(' ') && !file.contains(['/', '\\']);
    if !java {
        let function = function.trim().trim_start_matches("async ");
        return Frame::new(file, number, function);
    }
    // WHY: Java leaves the folder out, but it is the package.
    let code = function.rsplit('/').next().unwrap_or(function);
    let class = code.rsplit_once('.').map_or(code, |(class, _)| class);
    let folder = class
        .rsplit_once('.')
        .map(|(package, _)| package.replace('.', "/") + "/")
        .unwrap_or_default();
    Frame::new(&format!("{folder}{file}"), number, code)
}

/// `from a.rb:3:in 'go'` and `a.rb:3:in 'go'`.
fn ruby(line: &str) -> Option<Frame> {
    let line = line.strip_prefix("from ").unwrap_or(line);
    let (before, after) = line.split_once(":in ")?;
    let (file, number) = before.rsplit_once(':')?;
    let function = after.trim_start_matches(['`', '\'']);
    let function = function.split('\'').next().unwrap_or(function);
    Frame::new(file, number, function).filter(|frame| frame.file.contains(".rb"))
}

/// `#0 /app/a.php(3): go()`.
fn php(line: &str) -> Option<Frame> {
    let rest = line.strip_prefix('#')?;
    let (_, rest) = rest.split_once(' ')?;
    let (before, function) = rest.split_once("): ")?;
    let (file, number) = before.rsplit_once('(')?;
    let function = function.split('(').next().unwrap_or(function);
    Frame::new(file, number, function)
}

/// The frames of a text. The place where the error happened comes first.
pub fn frames(text: &str) -> Vec<Frame> {
    let mut found: Vec<Frame> = Vec::new();
    let mut python_from = None;
    let mut before = "";
    for line in text.lines() {
        let plain = line.trim();
        let mut frame = None;
        if let Some(read) = python(plain) {
            python_from.get_or_insert(found.len());
            found.push(read);
            before = plain;
            continue;
        }
        if plain == "Traceback (most recent call last):" {
            turn(&mut found, &mut python_from);
        } else if plain.starts_with("at ") {
            // WHY: Rust names the function in the line before.
            frame = at(plain).map(|frame| match before.split_once(": ") {
                Some((number, function))
                    if frame.function.is_empty()
                        && number.bytes().all(|byte| byte.is_ascii_digit()) =>
                {
                    Frame::new(&frame.file, &frame.line.to_string(), function).unwrap_or(frame)
                }
                _ => frame,
            });
        } else if line.starts_with('\t') && plain.contains(".go:") {
            let spot = plain.split(' ').next().unwrap_or(plain);
            let function = before
                .rsplit_once('(')
                .map_or(before, |(function, _)| function);
            let function = function.trim_start_matches("created by ");
            frame = spot
                .rsplit_once(':')
                .and_then(|(file, number)| Frame::new(file, number, function));
        } else if let Some((_, spot)) = plain
            .split_once("panicked at ")
            .filter(|_| plain.contains("thread '"))
        {
            let spot = spot
                .rsplit(", ")
                .next()
                .unwrap_or(spot)
                .trim_end_matches(':');
            frame = place(spot).and_then(|(file, number)| Frame::new(file, number, ""));
        } else if plain.contains(":in ") {
            frame = ruby(plain);
        } else if plain.starts_with('#') {
            frame = php(plain);
        }
        found.extend(frame);
        before = plain;
        if found.len() >= 500 {
            break;
        }
    }
    turn(&mut found, &mut python_from);
    found
}

/// Python writes the place of the error last, and the error that mattered in the end last too.
fn turn(found: &mut Vec<Frame>, from: &mut Option<usize>) {
    if let Some(from) = from.take() {
        let mut last = found.split_off(from);
        last.reverse();
        last.append(found);
        *found = last;
    }
}

/// The type and the message of the error that a text ends with.
pub fn error(text: &str) -> Option<(String, String)> {
    let lines = || {
        text.lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
    };
    if text.contains("Traceback (most recent call last)") {
        let mut last = None;
        let mut inside = false;
        for line in lines() {
            if line.trim_start().starts_with("Traceback (most recent") {
                inside = true;
            } else if inside && !line.starts_with([' ', '\t']) {
                last = split(line, false).or(last);
                inside = false;
            }
        }
        if last.is_some() {
            return last;
        }
    }
    for line in lines().take(50) {
        let line = line.trim();
        if let Some(message) = line.strip_prefix("panic: ") {
            return Some(("panic".into(), message.into()));
        }
        if line.contains("thread '") && line.contains("panicked at") {
            let message = lines()
                .skip_while(|other| other.trim() != line)
                .nth(1)
                .filter(|_| line.ends_with(':'))
                .unwrap_or(line);
            return Some(("panic".into(), message.trim().into()));
        }
        if line.starts_with("at ") || line.starts_with('#') {
            break;
        }
        let line = line
            .strip_prefix("Exception in thread \"")
            .and_then(|rest| rest.split_once("\" "))
            .map_or(line, |(_, rest)| rest);
        let line = [
            "Unhandled exception. ",
            "Uncaught ",
            "PHP Fatal error:  Uncaught ",
        ]
        .iter()
        .fold(line, |line, start| line.strip_prefix(start).unwrap_or(line));
        if let Some(found) = split(line, true) {
            return Some(found);
        }
    }
    None
}

/// `a.b.SomeError: message`.
fn split(line: &str, strict: bool) -> Option<(String, String)> {
    let (name, message) = line.split_once(':').unwrap_or((line, ""));
    let last = name.rsplit(['.', ':', '\\']).next().unwrap_or(name);
    let word = !name.is_empty()
        && name.len() < 200
        && last.starts_with(char::is_alphabetic)
        && name
            .chars()
            .all(|letter| letter.is_alphanumeric() || "._\\$".contains(letter));
    let named = [
        "Error",
        "Exception",
        "Throwable",
        "Fault",
        "Failure",
        "Interrupt",
        "Exit",
    ]
    .iter()
    .any(|end| last.ends_with(end));
    (word && (named || !strict)).then(|| (name.to_string(), message.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(text: &str) -> Option<(String, u32, String, bool)> {
        let frame = frames(text).into_iter().find(|frame| frame.own)?;
        Some((frame.file, frame.line, frame.function, frame.own))
    }

    #[test]
    fn frames_of_many_languages() {
        for (text, file, line, function) in [
            ("Traceback (most recent call last):\n  File \"/app/a.py\", line 3, in go\n    x()\n  File \"/app/b.py\", line 9, in x\n    raise\n  File \"/usr/lib/python3.12/json/decoder.py\", line 1, in decode\nValueError: no", "/app/b.py", 9, "x"),
            ("TypeError: x is not a function\n    at Object.<anonymous> (node:internal/main:1:1)\n    at Shop.pay (/srv/src/pay.js:12:7)\n    at async run (/srv/src/run.js:3:1)", "/srv/src/pay.js", 12, "Shop.pay"),
            ("Error: x\n    at file:///srv/a.mjs:4:9", "/srv/a.mjs", 4, ""),
            ("java.lang.IllegalStateException: no\n\tat java.base/java.util.Optional.get(Optional.java:143)\n\tat com.shop.Pay$Inner.run(Pay.java:31)\n\tat org.springframework.X.y(X.java:1)", "com/shop/Pay.java", 31, "com.shop.Pay$Inner.run"),
            ("System.Exception: no\n   at System.Linq.First() in /_/src/a.cs:line 3\n   at Shop.Pay.Run(String id) in C:\\src\\Pay.cs:line 44", "C:/src/Pay.cs", 44, "Shop.Pay.Run"),
            ("panic: no\n\ngoroutine 1 [running]:\nruntime.gopanic(0x1)\n\t/usr/local/go/src/runtime/panic.go:1 +0x1\nmain.(*Shop).Pay(0xc0, 0x1)\n\t/src/pay.go:17 +0x1d", "/src/pay.go", 17, "main.(*Shop).Pay"),
            ("thread 'main' panicked at src/pay.rs:8:13:\nno", "src/pay.rs", 8, ""),
            ("stack backtrace:\n   0: rust_begin_unwind\n             at /rustc/1/library/std/src/panicking.rs:1:5\n   1: shop::pay\n             at ./src/pay.rs:8:13", "./src/pay.rs", 8, "shop::pay"),
            ("app/pay.rb:5:in `pay': no (RuntimeError)\n\tfrom app/run.rb:2:in `<main>'", "app/pay.rb", 5, "pay"),
            ("PHP Fatal error:  Uncaught Exception: no\n#0 /srv/pay.php(12): Shop->pay()\n#1 {main}", "/srv/pay.php", 12, "Shop->pay"),
        ] {
            assert_eq!(first(text), Some((file.into(), line, function.into(), true)), "{text}");
        }
        assert!(frames("nothing here\nat noon: 12").is_empty());
    }

    #[test]
    fn the_error_of_a_trace() {
        for (text, name, message) in [
            ("Traceback (most recent call last):\n  File \"a.py\", line 1, in f\nKeyError: 'x'\n\nDuring handling of the above exception, another exception occurred:\n\nTraceback (most recent call last):\n  File \"b.py\", line 2, in g\nshop.PayFailed: late", "shop.PayFailed", "late"),
            ("Exception in thread \"main\" java.io.IOException: gone\n\tat a.B.c(B.java:1)", "java.io.IOException", "gone"),
            ("TypeError: x is not a function\n    at a (b.js:1:1)", "TypeError", "x is not a function"),
            ("panic: runtime error: index", "panic", "runtime error: index"),
            ("thread 'main' panicked at src/a.rs:1:2:\nno luck", "panic", "no luck"),
            ("saving failed\nSystem.IO.IOException: gone\n   at A.B()", "System.IO.IOException", "gone"),
        ] {
            assert_eq!(error(text), Some((name.into(), message.into())), "{text}");
        }
        assert_eq!(error("could not connect: timeout"), None);
    }
}
