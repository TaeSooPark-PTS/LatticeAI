//! Reads the stopped program and hides what is private in it.

use std::collections::BTreeMap;

use lattice_pack_sdk::PackResult;
use pack_mask::{kind_of_name, Masker};
use serde::Serialize;
use serde_json::{json, Value};

use crate::client::Client;

/// Most parts of one value that are read.
const MOST_PARTS: usize = 64;
/// Most variables in one snapshot.
const MOST_VARIABLES: usize = 3_000;
/// Longest value that is shown.
const LONGEST_VALUE: usize = 4_000;
/// Longest text that is read from memory for one Rust string.
const LONGEST_TEXT: u64 = 4_096;
/// Lines of code that are shown before and after the line where the program stands.
const CODE_AROUND: usize = 2;

/// How much to read.
#[derive(Debug, Clone, Copy)]
pub struct Reach {
    pub frames: usize,
    pub frames_with_variables: usize,
    pub depth: usize,
    pub globals: bool,
    pub all_threads: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Variable {
    pub name: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub value: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Variable>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Frame {
    pub function: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub code: Vec<Line>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Thread {
    /// Names the thread in later requests of the same session.
    pub id: i64,
    pub name: String,
    /// The thread that stopped the program.
    pub stopped: bool,
    pub frames: Vec<Frame>,
}

/// Where the source files of the program are, and how to shorten paths.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// Contents by file name.
    pub files: BTreeMap<String, String>,
    /// Folder of the pack. It means nothing to the reader, so it is left out.
    pub folder: String,
}

impl Sources {
    /// `/home/me/project/src/main.rs` as `~/project/src/main.rs`, and a given file as its name.
    fn shorten(&self, path: &str) -> String {
        let path = path.replace('\\', "/");
        if !self.folder.is_empty() {
            if let Some(rest) = path.strip_prefix(&self.folder) {
                return rest.trim_start_matches('/').to_owned();
            }
        }
        for homes in ["/home/", "/Users/"] {
            if let Some((_, rest)) = path.split_once(homes) {
                if let Some((_, inside)) = rest.split_once('/') {
                    return format!("~/{inside}");
                }
            }
        }
        path
    }

    fn around(&self, path: &str, line: usize, masker: &mut Masker) -> Vec<Line> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let Some(text) = self.files.get(name) else {
            return Vec::new();
        };
        text.lines()
            .enumerate()
            .map(|(index, text)| (index + 1, text))
            .skip(line.saturating_sub(CODE_AROUND + 1))
            .take_while(|(number, _)| *number <= line + CODE_AROUND)
            .map(|(line, text)| Line {
                line,
                text: masker.text(&cut(text.to_owned())),
            })
            .collect()
    }
}

/// Reads frames and variables. Nothing it returns has been masked yet.
struct Reader<'a> {
    client: &'a mut Client,
    left: usize,
}

fn cut(mut text: String) -> String {
    if text.len() > LONGEST_VALUE {
        let mut end = LONGEST_VALUE;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("...");
    }
    text
}

/// Characters and bytes, in the words of C, C++, Rust and Swift.
fn is_byte(kind: &str) -> bool {
    let bare = kind
        .trim_start_matches("const ")
        .trim_start_matches("volatile ")
        .trim_end_matches(" const");
    matches!(
        bare,
        "char"
            | "signed char"
            | "unsigned char"
            | "u8"
            | "i8"
            | "uint8_t"
            | "int8_t"
            | "std::byte"
            | "char8_t"
            | "UInt8"
            | "byte"
    )
}

/// `104`, `104 'h'`, `'h'`, `0x68` or `'\x68'` as a byte.
fn byte_of(value: &str) -> Option<u8> {
    let first = value.split(' ').next()?;
    if let Ok(number) = first.parse::<i16>() {
        return (-128..=255)
            .contains(&number)
            .then(|| u8::try_from(number & 0xff).ok())
            .flatten();
    }
    if let Some(digits) = first.strip_prefix("0x") {
        return u8::from_str_radix(digits, 16).ok();
    }
    let inner = value.strip_prefix('\'')?.strip_suffix('\'')?;
    match inner.as_bytes() {
        [byte] => Some(*byte),
        [b'\\', b'x', digits @ ..] => {
            u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
        }
        [b'\\', b'n'] => Some(b'\n'),
        [b'\\', b't'] => Some(b'\t'),
        [b'\\', b'r'] => Some(b'\r'),
        [b'\\', b'0', ..] => Some(0),
        [b'\\', byte] => Some(*byte),
        _ => None,
    }
}

/// Bytes as the text they hold, or only their number when they are not text.
fn show_bytes(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0);
    let text = &bytes[..end.unwrap_or(bytes.len())];
    let readable = |c: char| !c.is_control() || matches!(c, '\n' | '\t' | '\r');
    match std::str::from_utf8(text) {
        Ok(text) if text.chars().all(readable) => format!("{text:?}"),
        _ => format!("<{} bytes>", bytes.len()),
    }
}

/// The numbers of `[104, 117]` or `{104, 117}` when all of them are bytes.
fn listed_bytes(value: &str) -> Option<Vec<u8>> {
    let inner = value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .or_else(|| {
            value
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
        })?;
    inner.split(',').map(|part| byte_of(part.trim())).collect()
}

fn address(value: &str) -> Option<u64> {
    let at = value.find("0x")? + 2;
    let digits: String = value[at..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    u64::from_str_radix(&digits, 16)
        .ok()
        .filter(|address| *address != 0)
}

/// Undoes the escapes that a debugger puts into text.
fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            (_, Some('n')) => plain.push('\n'),
            (_, Some('t')) => plain.push('\t'),
            (_, Some('r')) => plain.push('\r'),
            (_, Some(other)) => plain.push(other),
            (c, None) => plain.push(c),
        }
    }
    plain
}

fn is_rust_text(kind: &str) -> bool {
    let bare = kind.trim_start_matches("&mut ").trim_start_matches('&');
    matches!(bare, "str" | "alloc::string::String" | "String")
}

impl Reader<'_> {
    /// Reads the parts of a scope or a value. Only one that says how many parts it has is read in
    /// pages: gdb fails when asked for more than there are.
    fn list(&mut self, holder: &Value, depth: usize) -> PackResult<Vec<Variable>> {
        let count = |field: &str| holder[field].as_u64().unwrap_or(0);
        let mut wish = json!({"variablesReference": holder["variablesReference"]});
        if count("namedVariables") + count("indexedVariables") > MOST_PARTS as u64 {
            wish["start"] = json!(0);
            wish["count"] = json!(MOST_PARTS);
        }
        let body = self.client.request("variables", &wish)?;
        let mut found = Vec::new();
        for item in body["variables"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MOST_PARTS)
        {
            if self.left == 0 {
                break;
            }
            self.left -= 1;
            found.push(self.variable(item, depth)?);
        }
        Ok(found)
    }

    fn variable(&mut self, item: &Value, depth: usize) -> PackResult<Variable> {
        let text = |field: &str| item[field].as_str().unwrap_or_default().to_owned();
        let mut variable = Variable {
            name: text("name"),
            kind: text("type"),
            value: cut(text("value")),
            parts: Vec::new(),
        };
        let reference = item["variablesReference"].as_u64().unwrap_or(0);
        if let Some(bytes) = listed_bytes(&variable.value)
            .filter(|bytes| bytes.len() >= 4 && variable.kind.contains("u8"))
        {
            variable.value = show_bytes(&bytes);
            return Ok(variable);
        }
        let is_text = variable.value.contains('"') && variable.kind.contains("char");
        if reference == 0 || is_text || variable.value.starts_with("<error") {
            return Ok(variable);
        }
        if is_rust_text(&variable.kind) {
            let parts = self.list(item, 6)?;
            if let Some(text) = self.rust_text(&parts) {
                variable.value = text;
                return Ok(variable);
            }
        }
        if depth == 0 {
            if variable.value.is_empty() {
                variable.value = "...".into();
            }
            return Ok(variable);
        }
        let parts = match self.list(item, depth - 1) {
            Ok(parts) => parts,
            Err(error) if error.code == lattice_pack_sdk::ErrorCode::Unavailable => {
                return Ok(variable);
            }
            Err(error) => return Err(error),
        };
        if parts.len() >= 4 && parts.iter().all(|part| is_byte(&part.kind)) {
            let bytes: Option<Vec<u8>> = parts.iter().map(|part| byte_of(&part.value)).collect();
            variable.value = bytes.map_or_else(
                || format!("<{} bytes>", parts.len()),
                |bytes| show_bytes(&bytes),
            );
            return Ok(variable);
        }
        variable.parts = parts;
        Ok(variable)
    }

    /// Reads a Rust string from memory. Debuggers without Rust's own printers show only its parts.
    fn rust_text(&mut self, parts: &[Variable]) -> Option<String> {
        fn find<'a>(
            parts: &'a [Variable],
            fits: &impl Fn(&Variable) -> bool,
        ) -> Option<&'a Variable> {
            parts
                .iter()
                .find(|part| fits(part))
                .or_else(|| parts.iter().find_map(|part| find(&part.parts, fits)))
        }
        let length = find(parts, &|part| {
            matches!(part.name.as_str(), "len" | "length")
        })?;
        let length = length.value.split(' ').next()?.parse::<u64>().ok()?;
        if length == 0 {
            return Some("\"\"".into());
        }
        let pointer = find(parts, &|part| {
            matches!(part.name.as_str(), "data_ptr" | "pointer") && part.kind.contains('*')
        })?;
        if let Some((_, quoted)) = pointer.value.split_once('"') {
            let text = unescape(quoted.strip_suffix('"')?);
            let text = text.get(..usize::try_from(length).ok()?).unwrap_or(&text);
            return Some(format!("{text:?}"));
        }
        let start = address(&pointer.value)?;
        let count = length.min(LONGEST_TEXT);
        let body = self
            .client
            .request(
                "readMemory",
                &json!({"memoryReference": format!("{start:#x}"), "offset": 0, "count": count}),
            )
            .ok()?;
        let bytes = decode_base64(body["data"].as_str()?)?;
        let mut shown = match std::str::from_utf8(&bytes) {
            Ok(text) => format!("{text:?}"),
            Err(error) if length > count => {
                format!(
                    "{:?}",
                    std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
                )
            }
            Err(_) => format!("<{length} bytes>"),
        };
        if length > count {
            shown.push_str("...");
        }
        Some(shown)
    }

    fn frame(&mut self, item: &Value, with_variables: bool, reach: Reach) -> PackResult<Frame> {
        let mut variables = Vec::new();
        if with_variables {
            let scopes = self
                .client
                .request("scopes", &json!({"frameId": item["id"]}))
                .unwrap_or_default();
            for scope in scopes["scopes"].as_array().into_iter().flatten() {
                let wanted = match scope["name"].as_str().unwrap_or_default() {
                    "Locals" | "Local" | "Arguments" | "Args" | "Closure" => true,
                    "Globals" | "Global" | "Statics" => reach.globals,
                    _ => false,
                };
                if wanted && scope["variablesReference"].as_u64().unwrap_or(0) > 0 {
                    variables.extend(self.list(scope, reach.depth)?);
                }
            }
        }
        Ok(Frame {
            function: item["name"].as_str().unwrap_or("??").to_owned(),
            file: item
                .pointer("/source/path")
                .or(item.pointer("/source/name"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            line: item["line"].as_u64().filter(|line| *line > 0),
            code: Vec::new(),
            variables,
        })
    }
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0_u32, 0);
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push(u8::try_from(bits >> count & 0xff).ok()?);
        }
    }
    Some(bytes)
}

/// Remembers every value that has a private name, before anything is shown: the same value may
/// also sit under a harmless name.
fn learn(variables: &[Variable], inherited: Option<pack_mask::Kind>, masker: &mut Masker) {
    for variable in variables {
        let kind = kind_of_name(&variable.name).or(inherited);
        if let Some(kind) = kind {
            if variable.value.contains(['"', '\'']) || variable.parts.is_empty() {
                masker.learn_printed(&variable.value, kind);
            }
        }
        learn(&variable.parts, kind, masker);
    }
}

fn mask(variable: &mut Variable, masker: &mut Masker) {
    let name = std::mem::take(&mut variable.name);
    let hides_all = kind_of_name(&name).filter(|_| !variable.parts.is_empty());
    variable.value = match hides_all {
        Some(kind) => {
            variable.parts.clear();
            masker.named(&name, "...hidden...");
            kind.marker().to_owned()
        }
        None => masker.named(&name, &variable.value),
    };
    variable.kind = masker.text(&variable.kind);
    for part in &mut variable.parts {
        mask(part, masker);
    }
    variable.name = masker.text(&name);
}

/// Whether a frame is in the program itself, not in the system or a language's own library. Those
/// have many variables that explain nothing.
fn is_own(item: &Value) -> bool {
    let path = item
        .pointer("/source/path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let is_system = [
        "/usr/", "/lib", "/rustc/", "/build/", "./", "../", "csu/", "nptl/", "sysdeps/", "<frozen",
    ]
    .iter()
    .any(|start| path.starts_with(start));
    !path.is_empty() && !is_system
}

/// Every thread of the stopped program, with private values hidden.
pub fn take(
    client: &mut Client,
    stopped: i64,
    reach: Reach,
    sources: &Sources,
    masker: &mut Masker,
) -> PackResult<Vec<Thread>> {
    let body = client.request("threads", &json!({}))?;
    let mut listed: Vec<(i64, String)> = body["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            Some((
                thread["id"].as_i64()?,
                thread["name"].as_str().unwrap_or("").to_owned(),
            ))
        })
        .collect();
    if !listed.iter().any(|(id, _)| *id == stopped) {
        listed.insert(0, (stopped, String::new()));
    }
    listed.sort_by_key(|(id, _)| (*id != stopped, *id));
    listed.truncate(if reach.all_threads { 32 } else { 1 });
    let mut reader = Reader {
        client,
        left: MOST_VARIABLES,
    };
    let mut threads = Vec::new();
    for (id, name) in listed {
        let is_stopped = id == stopped;
        let body = reader.client.request(
            "stackTrace",
            &json!({"threadId": id, "startFrame": 0, "levels": reach.frames}),
        );
        let body = match body {
            Ok(body) => body,
            Err(_) if !is_stopped => continue,
            Err(error) => return Err(error),
        };
        let mut frames = Vec::new();
        let mut looked_into = 0;
        let items = body["stackFrames"].as_array().cloned().unwrap_or_default();
        let has_own = items.iter().any(is_own);
        for item in items.iter().take(reach.frames) {
            let with_variables = is_stopped
                && looked_into < reach.frames_with_variables
                && (is_own(item) || !has_own);
            looked_into += usize::from(with_variables);
            frames.push(reader.frame(item, with_variables, reach)?);
        }
        threads.push(Thread {
            id,
            name,
            stopped: is_stopped,
            frames,
        });
    }
    for frame in threads.iter().flat_map(|thread| &thread.frames) {
        learn(&frame.variables, None, masker);
    }
    for thread in &mut threads {
        thread.name = masker.text(&thread.name);
        for frame in &mut thread.frames {
            frame.function = masker.text(&frame.function);
            if let Some(path) = &mut frame.file {
                if let Some(line) = frame.line.and_then(|line| usize::try_from(line).ok()) {
                    frame.code = sources.around(path, line, masker);
                }
                *path = masker.text(&sources.shorten(path));
            }
            for variable in &mut frame.variables {
                mask(variable, masker);
            }
        }
    }
    Ok(threads)
}

/// Finds a variable by its names, from a frame of the stopped thread down. Returns the reference
/// of what holds it, and its value.
pub fn find(
    client: &mut Client,
    thread: i64,
    frame: usize,
    path: &[String],
) -> PackResult<Option<(u64, String)>> {
    let body = client.request(
        "stackTrace",
        &json!({"threadId": thread, "startFrame": frame, "levels": 1}),
    )?;
    let Some(frame) = body["stackFrames"].get(0) else {
        return Ok(None);
    };
    let scopes = client.request("scopes", &json!({"frameId": frame["id"]}))?;
    for scope in scopes["scopes"].as_array().into_iter().flatten() {
        if scope["name"]
            .as_str()
            .is_none_or(|name| name.contains("Register"))
        {
            continue;
        }
        let mut holder = scope["variablesReference"].as_u64().unwrap_or(0);
        for (step, name) in path.iter().enumerate() {
            if holder == 0 {
                break;
            }
            let body = client.request("variables", &json!({"variablesReference": holder}))?;
            let found = body["variables"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|item| item["name"] == json!(name));
            let Some(found) = found else { break };
            if step + 1 == path.len() {
                let value = found["value"].as_str().unwrap_or_default().to_owned();
                return Ok(Some((holder, value)));
            }
            holder = found["variablesReference"].as_u64().unwrap_or(0);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable(name: &str, value: &str, parts: Vec<Variable>) -> Variable {
        Variable {
            name: name.into(),
            kind: String::new(),
            value: value.into(),
            parts,
        }
    }

    #[test]
    fn a_private_value_is_hidden_under_every_name() {
        let mut variables = vec![
            variable("copy", "0x7ff0 \"correct-horse-battery\"", vec![]),
            variable(
                "db_password",
                "{ptr, len}",
                vec![variable("ptr", "0x1 \"correct-horse-battery\"", vec![])],
            ),
            variable("retries", "3", vec![]),
        ];
        let mut masker = Masker::new();
        learn(&variables, None, &mut masker);
        for variable in &mut variables {
            mask(variable, &mut masker);
        }
        let shown = json!(variables).to_string();
        assert!(!shown.contains("horse"), "{shown}");
        assert!(shown.contains("\"3\""), "{shown}");
        assert!(variables[1].parts.is_empty());
    }

    #[test]
    fn bytes_are_shown_as_the_text_they_hold() {
        assert_eq!(listed_bytes("[104, 105]"), Some(vec![104, 105]));
        assert_eq!(listed_bytes("[1040, 105]"), None);
        assert_eq!(byte_of("104 'h'"), Some(b'h'));
        assert_eq!(byte_of("'\\xed'"), Some(0xed));
        assert_eq!(show_bytes("한글\0\0".as_bytes()), "\"한글\"");
        assert_eq!(show_bytes(&[1, 2, 3]), "<3 bytes>");
        assert_eq!(
            decode_base64("7ZWc6riA").as_deref(),
            Some("한글".as_bytes())
        );
    }

    #[test]
    fn paths_do_not_tell_who_built_the_program() {
        let sources = Sources {
            folder: "/work/debug-1/program".into(),
            ..Sources::default()
        };
        assert_eq!(sources.shorten("/home/taesoo/app/main.c"), "~/app/main.c");
        assert_eq!(sources.shorten("/work/debug-1/program/main.py"), "main.py");
        assert_eq!(sources.shorten("/usr/lib/x.c"), "/usr/lib/x.c");
    }
}
