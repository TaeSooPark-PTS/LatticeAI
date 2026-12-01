use std::path::{Path, PathBuf};

use lattice_harness_api::code::{ExecFailure, StackFrame, StackTraceExtractor};

use crate::fsutil::lexical_normalize;

#[derive(Debug, Clone, Copy, Default)]
pub struct StackTraceParser;

const VENDORED: &[&str] = &[
    "/site-packages/",
    "/dist-packages/",
    "/node_modules/",
    "/.cargo/registry/",
    "/rustc/",
];

pub fn in_workspace(file: &str, workspace_root: &str) -> bool {
    let file = file.strip_prefix("file://").unwrap_or(file);
    if file.starts_with("node:") || file.starts_with('<') || file.is_empty() {
        return false;
    }
    let root = Path::new(workspace_root);
    let joined = if Path::new(file).is_absolute() {
        PathBuf::from(file)
    } else {
        root.join(file)
    };
    let Some(normal) = lexical_normalize(&joined) else {
        return false;
    };
    let roots = [
        Some(root.to_path_buf()),
        root.canonicalize().ok(),
        lexical_normalize(root),
    ];
    let inside = roots
        .iter()
        .flatten()
        .any(|r| normal.starts_with(r) || normal.canonicalize().is_ok_and(|c| c.starts_with(r)));
    let text = normal.to_string_lossy().replace('\\', "/");
    inside && !VENDORED.iter().any(|v| text.contains(v))
}

fn frame(file: &str, line: u32, function: &str, root: &str) -> StackFrame {
    let file = file.strip_prefix("file://").unwrap_or(file).to_string();
    StackFrame {
        in_workspace: in_workspace(&file, root),
        file,
        line,
        function: function.to_string(),
    }
}

fn split_error(line: &str) -> (String, String) {
    match line.split_once(':') {
        Some((kind, message)) if !kind.contains(' ') || kind.ends_with("Error") => {
            (kind.trim().to_string(), message.trim().to_string())
        }
        _ => (line.trim().to_string(), String::new()),
    }
}

pub fn parse_python(stderr: &str, root: &str) -> Option<ExecFailure> {
    let lines: Vec<&str> = stderr.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| l.starts_with("Traceback (most recent call last):"))?;
    let mut frames = Vec::new();
    let mut last = None;
    for line in &lines[start + 1..] {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("File \"") {
            let Some((file, rest)) = rest.split_once('"') else {
                continue;
            };
            let rest = rest.trim_start_matches(',').trim();
            let Some(rest) = rest.strip_prefix("line ") else {
                continue;
            };
            let (number, function) = match rest.split_once(", in ") {
                Some((n, f)) => (n, f.trim()),
                None => (rest, "<module>"),
            };
            frames.push(frame(
                file,
                number.trim().parse().unwrap_or(0),
                function,
                root,
            ));
        } else if !line.starts_with(' ') && !line.trim().is_empty() {
            last = Some(*line);
        }
    }
    let (error_type, message) = split_error(last.unwrap_or("Exception"));
    frames.reverse();
    Some(ExecFailure {
        language: "python".to_string(),
        error_type,
        message,
        frames,
    })
}

fn parse_location(location: &str) -> Option<(String, u32)> {
    let mut parts = location.rsplitn(3, ':');
    let last = parts.next()?;
    let middle = parts.next()?;
    match (middle.parse::<u32>(), last.parse::<u32>()) {
        (Ok(line), Ok(_)) => Some((parts.next()?.to_string(), line)),
        (Err(_), Ok(line)) => {
            let file = match parts.next() {
                Some(head) => format!("{head}:{middle}"),
                None => middle.to_string(),
            };
            Some((file, line))
        }
        _ => None,
    }
}

pub fn parse_node(stderr: &str, root: &str) -> Option<ExecFailure> {
    let lines: Vec<&str> = stderr.lines().collect();
    let first_at = lines
        .iter()
        .position(|l| l.trim_start().starts_with("at "))?;
    let header = lines[..first_at]
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('^'))?;
    let (error_type, message) = split_error(header);
    let mut frames = Vec::new();
    for line in &lines[first_at..] {
        let Some(rest) = line.trim_start().strip_prefix("at ") else {
            if frames.is_empty() {
                continue;
            }
            break;
        };
        let (function, location) = match rest.rfind(" (") {
            Some(index) if rest.ends_with(')') => {
                (&rest[..index], &rest[index + 2..rest.len() - 1])
            }
            _ => ("<anonymous>", rest),
        };
        let function = function.strip_prefix("async ").unwrap_or(function);
        if let Some((file, number)) = parse_location(location) {
            frames.push(frame(&file, number, function, root));
        }
    }
    if frames.is_empty() {
        return None;
    }
    Some(ExecFailure {
        language: "javascript".to_string(),
        error_type,
        message,
        frames,
    })
}

pub fn parse_rust(stderr: &str, root: &str) -> Option<ExecFailure> {
    let lines: Vec<&str> = stderr.lines().collect();
    let index = lines.iter().position(|l| l.contains("panicked at "))?;
    let after = lines[index].split("panicked at ").nth(1)?.trim();
    let (location, message) = if let Some(location) = after.strip_suffix(':') {
        (
            location.to_string(),
            lines.get(index + 1).unwrap_or(&"").trim().to_string(),
        )
    } else if let Some(rest) = after.strip_prefix('\'') {
        let (message, location) = rest.rsplit_once("', ")?;
        (location.to_string(), message.to_string())
    } else {
        (after.to_string(), String::new())
    };
    let mut frames = Vec::new();
    if let Some((file, number)) = parse_location(&location) {
        frames.push(frame(&file, number, "<panic>", root));
    }
    let mut pending: Option<String> = None;
    for line in &lines[index + 1..] {
        let trimmed = line.trim();
        if let Some(location) = trimmed.strip_prefix("at ") {
            if let (Some(function), Some((file, number))) =
                (pending.take(), parse_location(location))
            {
                frames.push(frame(&file, number, &function, root));
            }
        } else if let Some((number, function)) = trimmed.split_once(": ") {
            if number.chars().all(|c| c.is_ascii_digit()) && !number.is_empty() {
                pending = Some(function.trim().to_string());
            }
        }
    }
    Some(ExecFailure {
        language: "rust".to_string(),
        error_type: "panic".to_string(),
        message,
        frames,
    })
}

pub fn parse_rustc(stderr: &str, root: &str) -> Option<ExecFailure> {
    let lines: Vec<&str> = stderr.lines().collect();
    let index = lines
        .iter()
        .position(|l| l.starts_with("error[E") || l.starts_with("error: "))?;
    let header = lines[index];
    let (error_type, message) = match header.strip_prefix("error[") {
        Some(rest) => {
            let (code, message) = rest.split_once("]: ")?;
            (code.to_string(), message.to_string())
        }
        None => ("error".to_string(), header["error: ".len()..].to_string()),
    };
    let frames: Vec<StackFrame> = lines[index..]
        .iter()
        .filter_map(|l| l.trim_start().strip_prefix("--> "))
        .filter_map(parse_location)
        .map(|(file, number)| frame(&file, number, "<compile>", root))
        .collect();
    if frames.is_empty() {
        return None;
    }
    Some(ExecFailure {
        language: "rust".to_string(),
        error_type,
        message,
        frames,
    })
}

impl StackTraceExtractor for StackTraceParser {
    fn extract(&self, stderr: &str, workspace_root: &str) -> Option<ExecFailure> {
        parse_python(stderr, workspace_root)
            .or_else(|| parse_rust(stderr, workspace_root))
            .or_else(|| parse_node(stderr, workspace_root))
            .or_else(|| parse_rustc(stderr, workspace_root))
    }
}
