//! Turns a crashing input into a unit test for the project it came from.

use std::fmt::Write as _;

use lattice_pack_sdk::{PackError, PackResult};
use serde::Deserialize;

use crate::minimize::is_text;

/// Longest input that is written into the test itself. A longer one gets a file.
const LONGEST_INLINE: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Rust,
    Python,
    C,
    Go,
    Javascript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Takes {
    #[default]
    Bytes,
    Text,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Wish {
    pub language: Language,
    /// The function that gets the input, for example `shop::order::parse` or `shop.order.parse`.
    #[serde(default)]
    pub call: Option<String>,
    /// The program that gets the input, when no function is named.
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub takes: Takes,
    /// Where the function comes from: a JavaScript file, a C header or a Go package.
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// The crash in words, for the reader of the test.
    #[serde(default)]
    pub crash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
}

impl File {
    /// Its name in the answer, where files have no folders.
    pub fn saved(&self) -> String {
        self.path.replace('/', "-")
    }
}

/// Letters, digits and underscores that make a name in every language here.
fn is_name(text: &str) -> bool {
    text.len() <= 100
        && text.starts_with(|letter: char| letter.is_ascii_alphabetic() || letter == '_')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn is_path(text: &str, separator: &str) -> bool {
    !text.is_empty() && text.split(separator).all(is_name)
}

/// The last name of a path and what stands before it.
fn split<'t>(call: &'t str, separator: &str) -> PackResult<(Option<&'t str>, &'t str)> {
    if !is_path(call, separator) {
        return Err(PackError::invalid(format!("`{call}` is no function name")).at("/call"));
    }
    Ok(call
        .rsplit_once(separator)
        .map_or((None, call), |(module, name)| (Some(module), name)))
}

fn camel(name: &str) -> String {
    name.split('_')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + letters.as_str()
            })
        })
        .collect()
}

/// A byte string for Rust, Python and C, which share these escapes. In C a digit after an escape
/// would join it, so octal escapes of a fixed length are used there.
fn byte_string(bytes: &[u8], octal: bool) -> String {
    let mut text = String::from("\"");
    for byte in bytes {
        match byte {
            b'"' => text.push_str("\\\""),
            b'\\' => text.push_str("\\\\"),
            b'\n' => text.push_str("\\n"),
            b'\t' => text.push_str("\\t"),
            b'\r' => text.push_str("\\r"),
            b'?' if octal => text.push_str("\\?"),
            0x20..=0x7e => text.push(char::from(*byte)),
            _ if octal => drop(write!(text, "\\{byte:03o}")),
            _ => drop(write!(text, "\\x{byte:02x}")),
        }
    }
    text.push('"');
    text
}

/// A text literal. `escape` writes a character that would not be seen.
fn text_string(text: &str, escape: fn(u32) -> String) -> String {
    let mut literal = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '\t' => literal.push_str("\\t"),
            '\r' => literal.push_str("\\r"),
            letter if letter.is_control() || is_unseen(letter) => {
                literal.push_str(&escape(u32::from(letter)));
            }
            letter => literal.push(letter),
        }
    }
    literal.push('"');
    literal
}

/// Characters that change how source code looks without being seen.
fn is_unseen(letter: char) -> bool {
    matches!(letter,
        '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

struct Draft<'a> {
    wish: &'a Wish,
    name: String,
    input: &'a [u8],
    text: Option<&'a str>,
    /// Name of the file with the input, when it does not fit into the test.
    file: Option<String>,
}

/// Writes the test and, for a long input, the file that it reads.
pub fn write(wish: &Wish, input: &[u8], ending: &str) -> PackResult<Vec<File>> {
    let name = wish
        .name
        .clone()
        .unwrap_or_else(|| "crash_regression".to_owned());
    if !is_name(&name) {
        return Err(PackError::invalid("use letters, digits and underscores").at("/name"));
    }
    let text = std::str::from_utf8(input).ok();
    if wish.takes == Takes::Text && text.is_none() {
        return Err(
            PackError::invalid("the input is no text, so the function must take bytes")
                .at("/takes"),
        );
    }
    if wish.call.is_some() == wish.program.is_some() {
        return Err(PackError::invalid("name either a function or a program").at("/call"));
    }
    let draft = Draft {
        file: (input.len() > LONGEST_INLINE && wish.language != Language::Go)
            .then(|| format!("{name}.{ending}")),
        wish,
        name,
        input,
        text,
    };
    let mut files = match wish.language {
        Language::Rust => draft.rust()?,
        Language::Python => draft.python()?,
        Language::C => draft.c()?,
        Language::Go => draft.go()?,
        Language::Javascript => draft.javascript()?,
    };
    if let Some(file) = &draft.file {
        files.push(File {
            path: format!("tests/fixtures/{file}"),
            media_type: "application/octet-stream",
            bytes: input.to_vec(),
        });
    }
    Ok(files)
}

impl Draft<'_> {
    fn call(&self) -> PackResult<&str> {
        self.wish.call.as_deref().ok_or_else(|| {
            PackError::invalid("tests in this language need the name of a function").at("/call")
        })
    }

    /// Says what crashed, without line breaks that would end a comment.
    fn story(&self) -> String {
        let crash = self.wish.crash.as_deref().unwrap_or("a crash");
        let plain: String = crash
            .chars()
            .map(|letter| {
                if letter.is_control() || is_unseen(letter) {
                    ' '
                } else {
                    letter
                }
            })
            .take(200)
            .collect();
        format!("This input caused: {}", plain.trim())
            .replace("*/", "* /")
            .replace("\"\"\"", "'''")
    }

    fn rust(&self) -> PackResult<Vec<File>> {
        let story = self.story();
        let name = &self.name;
        let text = (self.wish.takes == Takes::Text)
            .then_some(self.text)
            .flatten();
        let (kind, value) = match (&self.file, text) {
            (Some(file), None) => ("&[u8]", format!("include_bytes!(\"fixtures/{file}\")")),
            (Some(file), Some(_)) => ("&str", format!("include_str!(\"fixtures/{file}\")")),
            (None, None) => ("&[u8]", format!("b{}", byte_string(self.input, false))),
            (None, Some(text)) => ("&str", text_string(text, |code| format!("\\u{{{code:x}}}"))),
        };
        let body = match &self.wish.program {
            None => {
                let call = self.call()?;
                split(call, "::")?;
                format!("/// {story}\n#[test]\nfn {name}() {{\n    let input: {kind} = {value};\n    let _ = {call}(input);\n}}\n")
            }
            Some(program) => {
                if !is_name(&program.replace('-', "_")) {
                    return Err(PackError::invalid("this is no program name").at("/program"));
                }
                let bytes = if text.is_some() { ".as_bytes()" } else { "" };
                format!("use std::io::{{Error, Write}};\nuse std::process::{{Command, Stdio}};\n\n/// {story}\n#[test]\nfn {name}() -> Result<(), Error> {{\n    let input: {kind} = {value};\n    let mut program = Command::new(env!(\"CARGO_BIN_EXE_{program}\"))\n        .stdin(Stdio::piped())\n        .spawn()?;\n    if let Some(mut stdin) = program.stdin.take() {{\n        let _ = stdin.write_all(input{bytes});\n    }}\n    let status = program.wait()?;\n    assert!(!matches!(status.code(), None | Some(101)), \"{{status}}\");\n    Ok(())\n}}\n")
            }
        };
        Ok(vec![source(
            format!("tests/{name}.rs"),
            "text/x-rust",
            body,
        )])
    }

    fn python(&self) -> PackResult<Vec<File>> {
        let story = self.story();
        let name = &self.name;
        let title = camel(name);
        let as_text = self.wish.takes == Takes::Text && self.wish.program.is_none();
        let value = match (&self.file, self.text) {
            (Some(file), _) => {
                let read = if as_text {
                    "read_text(encoding=\"utf-8\")"
                } else {
                    "read_bytes()"
                };
                format!("(Path(__file__).parent / \"fixtures\" / \"{file}\").{read}")
            }
            (None, Some(text)) if as_text => text_string(text, |code| format!("\\U{code:08x}")),
            (None, _) => format!("b{}", byte_string(self.input, false)),
        };
        let path = if self.file.is_some() {
            "from pathlib import Path\n"
        } else {
            ""
        };
        let body = match &self.wish.program {
            None => {
                let (module, function) = split(self.call()?, ".")?;
                let import = module.map_or_else(
                    || format!("import {function}"),
                    |module| format!("from {module} import {function}"),
                );
                format!("import unittest\n{path}\n{import}\n\n\nclass {title}(unittest.TestCase):\n    def test_{name}(self):\n        \"\"\"{story}\"\"\"\n        data = {value}\n        {function}(data)\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n")
            }
            Some(program) => {
                let program = text_string(program, |code| format!("\\U{code:08x}"));
                format!("import subprocess\nimport unittest\n{path}\n\nclass {title}(unittest.TestCase):\n    def test_{name}(self):\n        \"\"\"{story}\"\"\"\n        data = {value}\n        done = subprocess.run([{program}], input=data, capture_output=True, timeout=60)\n        self.assertGreaterEqual(done.returncode, 0, done.stderr)\n        self.assertNotIn(b\"Traceback\", done.stderr)\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n")
            }
        };
        Ok(vec![source(
            format!("tests/test_{name}.py"),
            "text/x-python",
            body,
        )])
    }

    fn c(&self) -> PackResult<Vec<File>> {
        let (_, call) = split(self.call()?, "::")?;
        let story = self.story();
        let declared = match (&self.wish.module, self.wish.takes) {
            (Some(header), _) => {
                if header.contains(['"', '\n', '\\']) {
                    return Err(PackError::invalid("this is no header file").at("/module"));
                }
                format!("#include \"{header}\"\n")
            }
            (None, Takes::Text) => format!("int {call}(const char *text);\n"),
            (None, Takes::Bytes) => format!("int {call}(const uint8_t *data, size_t size);\n"),
        };
        let run = match self.wish.takes {
            Takes::Text => format!("{call}((const char *)data);"),
            Takes::Bytes => format!("{call}(data, size);"),
        };
        let name = &self.name;
        let body = match &self.file {
            None => {
                let literal = byte_string(self.input, true);
                format!("#include <stddef.h>\n#include <stdint.h>\n\n{declared}\n/* {story} */\nint main(void) {{\n    static const uint8_t data[] = {literal};\n    size_t size = sizeof data - 1;\n    (void)size;\n    {run}\n    return 0;\n}}\n")
            }
            Some(file) => format!("#include <stddef.h>\n#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n\n{declared}\n/* {story} */\nint main(void) {{\n    FILE *file = fopen(\"fixtures/{file}\", \"rb\");\n    if (file == NULL) {{\n        return 77;\n    }}\n    size_t room = {room};\n    uint8_t *data = calloc(room + 1, 1);\n    if (data == NULL) {{\n        fclose(file);\n        return 77;\n    }}\n    size_t size = fread(data, 1, room, file);\n    (void)size;\n    fclose(file);\n    {run}\n    free(data);\n    return 0;\n}}\n", room = self.input.len()),
        };
        Ok(vec![source(format!("tests/{name}.c"), "text/x-c", body)])
    }

    /// Go reads found inputs from `testdata/fuzz`, so the test comes with one of these as well.
    fn go(&self) -> PackResult<Vec<File>> {
        let (_, call) = split(self.call()?, ".")?;
        let package = self.wish.module.as_deref().unwrap_or("main");
        if !is_name(package) {
            return Err(PackError::invalid("this is no Go package name").at("/module"));
        }
        let story = self.story();
        let title = camel(&self.name);
        let as_text = self.wish.takes == Takes::Text;
        let (kind, make) = if as_text {
            ("string", "string")
        } else {
            ("[]byte", "[]byte")
        };
        let quoted = byte_string(self.input, false);
        let corpus = format!("go test fuzz v1\n{make}({quoted})\n");
        let body = format!("package {package}\n\nimport \"testing\"\n\n// {story}\nfunc Fuzz{title}(f *testing.F) {{\n\tf.Fuzz(func(t *testing.T, data {kind}) {{\n\t\t{call}(data)\n\t}})\n}}\n");
        Ok(vec![
            source(format!("{}_test.go", self.name), "text/x-go", body),
            source(
                format!("testdata/fuzz/Fuzz{title}/{}", self.name),
                "text/plain",
                corpus,
            ),
        ])
    }

    fn javascript(&self) -> PackResult<Vec<File>> {
        let (_, call) = split(self.call()?, ".")?;
        let module = self.wish.module.as_deref().ok_or_else(|| {
            PackError::invalid("name the file that exports the function").at("/module")
        })?;
        let story = text_string(&self.story(), |code| format!("\\u{{{code:x}}}"));
        let module = text_string(module, |code| format!("\\u{{{code:x}}}"));
        let as_text = self.wish.takes == Takes::Text;
        let value = match (&self.file, self.text) {
            (Some(file), _) => format!(
                "readFileSync(new URL(\"./fixtures/{file}\", import.meta.url){})",
                if as_text { ", \"utf8\"" } else { "" }
            ),
            (None, Some(text)) if as_text => text_string(text, |code| format!("\\u{{{code:x}}}")),
            (None, _) => {
                let numbers: Vec<String> = self.input.iter().map(u8::to_string).collect();
                format!("Uint8Array.from([{}])", numbers.join(", "))
            }
        };
        let read = if self.file.is_some() {
            "import { readFileSync } from \"node:fs\";\n"
        } else {
            ""
        };
        let body = format!("{read}import test from \"node:test\";\nimport {{ {call} }} from {module};\n\ntest({story}, async () => {{\n  const input = {value};\n  await {call}(input);\n}});\n");
        Ok(vec![source(
            format!("tests/{}.test.mjs", self.name),
            "text/javascript",
            body,
        )])
    }
}

fn source(path: String, media_type: &'static str, text: String) -> File {
    File {
        path,
        media_type,
        bytes: text.into_bytes(),
    }
}

/// How an input looks in an answer: text as text, anything else as the first bytes in hex.
pub fn preview(input: &[u8]) -> String {
    const LONGEST: usize = 400;
    if is_text(input) {
        let text = String::from_utf8_lossy(input);
        let mut shown: String = text.chars().take(LONGEST).collect();
        if shown.len() < text.len() {
            shown.push('…');
        }
        return shown;
    }
    let mut shown = String::new();
    for byte in input.iter().take(LONGEST / 4) {
        let _ = write!(shown, "{byte:02x} ");
    }
    if input.len() > LONGEST / 4 {
        shown.push('…');
    }
    shown.trim_end().to_owned()
}
