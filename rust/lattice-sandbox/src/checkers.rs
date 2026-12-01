use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use lattice_harness_api::code::{Diagnostic, GateKind, Severity};

use crate::config::SandboxConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputFormat {
    Ruff,
    Mypy,
    Tsc,
}

#[derive(Debug, Clone)]
pub(crate) struct Checker {
    pub program: &'static str,
    pub gate: GateKind,
    pub extensions: &'static [&'static str],
    pub format: OutputFormat,
}

impl Checker {
    pub fn applies_to(&self, rel: &str) -> bool {
        Path::new(rel)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .is_some_and(|e| self.extensions.contains(&e.as_str()))
    }

    fn args(&self, config: &SandboxConfig) -> Vec<String> {
        match self.format {
            OutputFormat::Ruff => vec![
                "check".into(),
                "--output-format=concise".into(),
                "--no-cache".into(),
                "--no-fix".into(),
            ],
            OutputFormat::Mypy => vec![
                "--no-error-summary".into(),
                "--show-column-numbers".into(),
                "--no-color-output".into(),
                "--cache-dir".into(),
                config
                    .gate_cache_dir()
                    .join("mypy")
                    .to_string_lossy()
                    .into_owned(),
            ],
            OutputFormat::Tsc => vec!["--noEmit".into(), "--pretty".into(), "false".into()],
        }
    }
}

pub(crate) fn catalog() -> Vec<Checker> {
    vec![
        Checker {
            program: "ruff",
            gate: GateKind::Lint,
            extensions: &["py", "pyi"],
            format: OutputFormat::Ruff,
        },
        Checker {
            program: "mypy",
            gate: GateKind::TypeCheck,
            extensions: &["py", "pyi"],
            format: OutputFormat::Mypy,
        },
        Checker {
            program: "tsc",
            gate: GateKind::TypeCheck,
            extensions: &["ts", "tsx", "mts", "cts"],
            format: OutputFormat::Tsc,
        },
    ]
}

pub(crate) fn gate_label(gate: GateKind) -> &'static str {
    match gate {
        GateKind::Syntax => "syntax",
        GateKind::Lint => "lint",
        GateKind::TypeCheck => "type check",
        GateKind::Lsp => "lsp",
        GateKind::Policy => "policy",
    }
}

pub(crate) fn locate(dirs: &[PathBuf], program: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let program = format!("{program}.exe");
    let program: &std::ffi::OsStr = program.as_ref();
    dirs.iter().map(|dir| dir.join(program)).find(|candidate| {
        std::fs::metadata(candidate)
            .map(|meta| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    meta.is_file() && meta.permissions().mode() & 0o111 != 0
                }
                #[cfg(windows)]
                {
                    meta.is_file()
                }
            })
            .unwrap_or(false)
    })
}

pub(crate) async fn run(
    config: &SandboxConfig,
    root: &Path,
    checker: &Checker,
    program: &Path,
    targets: &[(String, PathBuf)],
) -> Result<Vec<Diagnostic>, String> {
    let path_value = std::env::join_paths(&config.tool_dirs).map_err(|error| error.to_string())?;
    let mut command = tokio::process::Command::new(program);
    command
        .args(checker.args(config))
        .args(targets.iter().map(|(rel, _)| rel.as_str()))
        .current_dir(root)
        .env_clear()
        .env("PATH", path_value)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|e| format!("failed to start: {e}"))?;
    let output = tokio::time::timeout(
        Duration::from_millis(config.gate_timeout_ms),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| format!("timed out after {} ms", config.gate_timeout_ms))?
    .map_err(|e| format!("failed to run: {e}"))?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let diagnostics = parse(checker, &text);
    if !output.status.success() && diagnostics.is_empty() {
        return Err(format!(
            "exited with {} without parseable diagnostics",
            output.status
        ));
    }
    Ok(diagnostics)
}

pub(crate) fn parse(checker: &Checker, text: &str) -> Vec<Diagnostic> {
    text.lines()
        .filter_map(|line| match checker.format {
            OutputFormat::Ruff => parse_ruff(line),
            OutputFormat::Mypy => parse_mypy(line),
            OutputFormat::Tsc => parse_tsc(line),
        })
        .map(|mut d| {
            d.gate = checker.gate;
            d
        })
        .collect()
}

fn split_location(line: &str) -> Option<(String, u32, u32, &str)> {
    let mut parts = line.splitn(4, ':');
    let file = parts.next()?.trim().to_string();
    let row = parts.next()?.trim().parse().ok()?;
    let third = parts.next()?;
    match third.trim().parse::<u32>() {
        Ok(column) => Some((file, row, column, parts.next().unwrap_or("").trim())),
        Err(_) => {
            let rest_start = line.find(third)?;
            Some((file, row, 0, line[rest_start..].trim()))
        }
    }
}

fn parse_ruff(line: &str) -> Option<Diagnostic> {
    let (file, row, column, rest) = split_location(line)?;
    let (code, message) = rest.split_once(' ')?;
    if code.is_empty() || !code.chars().next()?.is_ascii_uppercase() {
        return None;
    }
    let severity = if code.starts_with('F') || code.starts_with("E9") {
        Severity::Error
    } else {
        Severity::Warning
    };
    Some(Diagnostic {
        gate: GateKind::Lint,
        severity,
        file,
        line: row,
        column,
        code: code.to_string(),
        message: message.trim().to_string(),
    })
}

fn parse_mypy(line: &str) -> Option<Diagnostic> {
    let (file, row, column, rest) = split_location(line)?;
    let (level, message) = rest.split_once(':')?;
    let severity = match level.trim() {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        "note" => Severity::Info,
        _ => return None,
    };
    let message = message.trim();
    let (message, code) = match message.rfind("  [") {
        Some(index) if message.ends_with(']') => (
            message[..index].trim(),
            message[index + 3..message.len() - 1].to_string(),
        ),
        _ => (message, "mypy".to_string()),
    };
    Some(Diagnostic {
        gate: GateKind::TypeCheck,
        severity,
        file,
        line: row,
        column,
        code,
        message: message.to_string(),
    })
}

fn parse_tsc(line: &str) -> Option<Diagnostic> {
    let open = line.find('(')?;
    let close = line[open..].find("):")? + open;
    let (row, column) = line[open + 1..close].split_once(',')?;
    let rest = line[close + 2..].trim();
    let (level, rest) = rest.split_once(' ')?;
    let severity = match level {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        _ => return None,
    };
    let (code, message) = rest.split_once(':')?;
    Some(Diagnostic {
        gate: GateKind::TypeCheck,
        severity,
        file: line[..open].trim().to_string(),
        line: row.trim().parse().ok()?,
        column: column.trim().parse().ok()?,
        code: code.trim().to_string(),
        message: message.trim().to_string(),
    })
}
