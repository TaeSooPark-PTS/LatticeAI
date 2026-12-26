//! Debuggers that this computer has.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use pack_confine::{find_program, run, Limits, Spec};
use serde::{Deserialize, Serialize};

const PYTHON_ADAPTER: &str = include_str!("python/adapter.py");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Gdb,
    Lldb,
    Python,
}

#[derive(Debug, Clone, Serialize)]
pub struct Adapter {
    pub kind: Kind,
    #[serde(skip)]
    pub program: PathBuf,
    pub version: String,
}

/// First version of gdb that speaks the protocol well enough: it reports crashes and can change
/// variables.
const FIRST_GDB: u32 = 14;

const GDB_SETTINGS: &[&str] = &[
    "set auto-load local-gdbinit off",
    "set auto-load safe-path /usr/share/gdb/auto-load:/usr/lib:/usr/local/lib",
    "set debuginfod enabled off",
    "set confirm off",
    "set print elements 4096",
];

/// Gives the program its standard input. The path is seen from the folder the program runs in.
const GDB_STDIN: &str = r#"set exec-wrapper /bin/sh -c 'exec "$0" "$@" < ../input/stdin'"#;

const LLDB_NAMES: &[&str] = &[
    "lldb-dap",
    "lldb-dap-23",
    "lldb-dap-22",
    "lldb-dap-21",
    "lldb-dap-20",
    "lldb-dap-19",
    "lldb-dap-18",
    "lldb-vscode",
];

/// Runs a debugger's own version command inside the sandbox.
fn version_line(program: &Path, args: &[&str]) -> Option<String> {
    let done = run(&Spec {
        program: program.to_path_buf(),
        args: args.iter().map(OsString::from).collect(),
        cwd: PathBuf::from(if cfg!(windows) { r"C:\Windows" } else { "/usr" }),
        env: vec![
            ("LC_ALL".into(), "C".into()),
            ("HOME".into(), "/nonexistent".into()),
        ],
        limits: Limits {
            wall_ms: 15_000,
            ..Limits::default()
        },
        sparse_memory: true,
        ..Spec::default()
    })
    .ok()
    .filter(pack_confine::Finished::succeeded)?;
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    text.lines()
        .find(|line| line.contains(|c: char| c.is_ascii_digit()))
        .map(|line| line.trim().to_owned())
}

/// The last word of a version line that starts with a number: `15.1` or `3.13.18`.
fn version_number(line: &str) -> String {
    line.split_whitespace()
        .rev()
        .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .unwrap_or_default()
        .to_owned()
}

fn gdb() -> Option<Adapter> {
    let program = find_program(&["gdb"])?;
    let version = version_number(&version_line(
        &program,
        &[
            "-nx",
            "-batch",
            "-ex",
            "python import gdb.dap; print('gdb ' + gdb.VERSION)",
        ],
    )?);
    (major(&version)? >= FIRST_GDB).then_some(Adapter {
        kind: Kind::Gdb,
        program,
        version,
    })
}

/// Whether this version of lldb works in the sandbox. Versions 20 and 21 crash when a source file is
/// there but may not be read, which is what the sandbox of Linux answers for files out of reach.
fn survives_the_sandbox(version: &str) -> bool {
    !cfg!(target_os = "linux") || !matches!(major(version), Some(20 | 21))
}

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

/// The version in the path where Linux distributions install lldb: `/usr/lib/llvm-20/bin/lldb-dap`.
fn version_in_path(program: &Path) -> Option<String> {
    program.iter().find_map(|part| {
        let version = part.to_str()?.strip_prefix("llvm-")?;
        major(version).map(|_| version.to_owned())
    })
}

fn lldb() -> Option<Adapter> {
    LLDB_NAMES.iter().find_map(|name| {
        let program = find_program(&[name])?;
        let own = version_line(&program, &["--version"]);
        let version = own
            .or_else(|| {
                let shell = name.replace("-dap", "").replace("-vscode", "");
                version_line(&find_program(&[&shell])?, &["--version"])
            })
            .map(|line| version_number(&line))
            .or_else(|| version_in_path(&program.canonicalize().ok()?))
            .unwrap_or_default();
        survives_the_sandbox(&version).then_some(Adapter {
            kind: Kind::Lldb,
            program,
            version,
        })
    })
}

fn python() -> Option<Adapter> {
    let program = find_program(&["python3", "python"])?;
    let version = version_number(&version_line(
        &program,
        &[
            "-I",
            "-c",
            "import sys; print('Python', sys.version.split()[0])",
        ],
    )?);
    let mut parts = version
        .split('.')
        .filter_map(|part| part.parse::<u32>().ok());
    (parts.next() == Some(3) && parts.next()? >= 8).then_some(Adapter {
        kind: Kind::Python,
        program,
        version,
    })
}

/// Every debugger that works here, the preferred one first. Looked up once.
pub fn all() -> &'static [Adapter] {
    static FOUND: OnceLock<Vec<Adapter>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let native = if cfg!(target_os = "macos") {
            [lldb(), gdb()]
        } else {
            [gdb(), lldb()]
        };
        native.into_iter().chain([python()]).flatten().collect()
    })
}

/// Chooses a debugger for a program, or the one that was asked for.
pub fn choose(wanted: Option<Kind>, is_python: bool) -> PackResult<&'static Adapter> {
    let fits = |adapter: &&Adapter| match wanted {
        Some(kind) => adapter.kind == kind,
        None => (adapter.kind == Kind::Python) == is_python,
    };
    all().iter().find(fits).ok_or_else(|| {
        let needed = match (wanted, is_python) {
            (Some(Kind::Python), _) | (None, true) => "Python 3.8 or newer",
            (Some(Kind::Gdb), _) => "gdb 14 or newer",
            (Some(Kind::Lldb), _) if cfg!(target_os = "linux") => "lldb-dap 22 or newer",
            (Some(Kind::Lldb), _) => "lldb-dap",
            (None, false) if cfg!(target_os = "linux") => {
                "gdb 14 or newer, or lldb-dap 22 or newer"
            }
            (None, false) => "gdb 14 or newer, or lldb-dap",
        };
        PackError::new(
            ErrorCode::Unavailable,
            format!("this computer has no debugger for it; install {needed}"),
        )
    })
}

impl Adapter {
    /// Arguments that make the program speak the protocol on its standard input and output, and
    /// ignore every settings file. `home` is a folder that the adapter may read.
    pub fn arguments(&self, home: &Path, has_stdin: bool) -> PackResult<Vec<OsString>> {
        let mut args: Vec<OsString> = Vec::new();
        match self.kind {
            Kind::Gdb => {
                args.extend(["-nx", "-q", "-i", "dap"].map(OsString::from));
                for setting in GDB_SETTINGS {
                    args.extend(["-iex", *setting].map(OsString::from));
                }
                if has_stdin {
                    args.extend(["-iex", GDB_STDIN].map(OsString::from));
                }
            }
            Kind::Lldb => {}
            Kind::Python => {
                let script = home.join("adapter.py");
                std::fs::write(&script, PYTHON_ADAPTER)
                    .map_err(|error| PackError::internal(error.to_string()))?;
                args.extend(["-I", "-B", "-u", "-X", "utf8"].map(OsString::from));
                args.push(script.into());
            }
        }
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_numbers_are_found_in_version_lines() {
        assert_eq!(
            version_number("GNU gdb (Ubuntu 15.1-1ubuntu1~24.04.1) 15.1"),
            "15.1"
        );
        assert_eq!(version_number("lldb version 18.1.3"), "18.1.3");
        assert_eq!(version_number("LLVM version 21.1.8"), "21.1.8");
        assert_eq!(version_number("nothing"), "");
        let path = |path: &str| version_in_path(Path::new(path));
        assert_eq!(path("/usr/lib/llvm-20/bin/lldb-dap").as_deref(), Some("20"));
        assert_eq!(path("/opt/llvm-tools/bin/lldb-dap"), None);
    }

    #[test]
    fn versions_that_crash_in_the_sandbox_are_passed_over_on_linux() {
        for version in ["20.1.8", "21.1.8"] {
            assert_eq!(survives_the_sandbox(version), !cfg!(target_os = "linux"));
        }
        for version in ["18.1.3", "19.1.7", "22.1.0", "1700.0.9", ""] {
            assert!(survives_the_sandbox(version), "{version}");
        }
    }
}
