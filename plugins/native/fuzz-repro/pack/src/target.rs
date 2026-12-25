//! The program under test: where it lies, how it gets its input, and what it may use.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use lattice_pack_sdk::{read_all, Blob, ErrorCode, Host, PackError, PackResult, Request};
use pack_confine::{find_program, ConfineError, Limits, Purpose, Spec};
use serde::Deserialize;

const LARGEST_PROGRAM: u64 = 512 * 1024 * 1024;
const LARGEST_SUPPORT: u64 = 64 * 1024 * 1024;

/// How the program gets its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feed {
    #[default]
    Stdin,
    /// The path stands where an argument says `{input}`, or comes last.
    File,
}

/// The part of the input that says how to run the program.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub feed: Feed,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub failing_exit: bool,
    pub cpu_ms: u64,
    pub wall_ms: u64,
    pub memory_mib: u64,
    pub processes: u32,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            feed: Feed::Stdin,
            args: Vec::new(),
            env: BTreeMap::new(),
            failing_exit: false,
            cpu_ms: 5_000,
            wall_ms: 10_000,
            memory_mib: 512,
            processes: 16,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Native,
    /// A native program with the fuzzer of LLVM built in.
    Fuzzer,
    Python,
    Javascript,
}

/// Folders of one action, made inside the work folder of the pack and removed after it.
struct Folders(PathBuf);

impl Folders {
    fn make() -> PackResult<Self> {
        let here = std::env::current_dir().map_err(|error| io(&error))?;
        for number in 0..1_000 {
            let root = here.join(format!("fuzz-{}-{number}", std::process::id()));
            match std::fs::create_dir(&root) {
                Ok(()) => return Ok(Self(root)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io(&error)),
            }
        }
        Err(PackError::internal("no free folder for the program"))
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn io(error: &std::io::Error) -> PackError {
    PackError::internal(error.to_string())
}

pub fn confined(error: &ConfineError) -> PackError {
    let code = match error {
        ConfineError::Unavailable(_) => ErrorCode::Unsupported,
        _ => ErrorCode::Unavailable,
    };
    PackError::new(code, error.to_string())
}

pub fn file_name(blob: &Blob) -> PackResult<String> {
    let name = blob.name.rsplit(['/', '\\']).next().unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." || name.contains(char::is_control) {
        return Err(PackError::invalid(format!(
            "`{}` is not a file name",
            blob.name
        )));
    }
    Ok(name.to_owned())
}

/// The ending of a file name, when it is a plain one.
pub fn extension(name: &str) -> Option<&str> {
    let (stem, extension) = name.rsplit_once('.')?;
    let plain = extension.bytes().all(|byte| byte.is_ascii_alphanumeric());
    (!stem.is_empty() && !extension.is_empty() && extension.len() <= 8 && plain)
        .then_some(extension)
}

/// Whether the bytes are a program for this system and processor.
fn runs_here(bytes: &[u8]) -> bool {
    if cfg!(target_os = "macos") {
        return matches!(
            bytes.get(..4),
            Some([0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe])
        );
    }
    if cfg!(windows) {
        return bytes.starts_with(b"MZ");
    }
    let machine = bytes
        .get(18..20)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    let own = if cfg!(target_arch = "aarch64") {
        183
    } else {
        62
    };
    bytes.starts_with(b"\x7fELF\x02") && machine == Some(own)
}

/// Whether the bytes are the debug file that macOS keeps next to a program.
fn is_debug_file(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) && bytes.get(12..16) == Some(&[10, 0, 0, 0])
}

fn holds(bytes: &[u8], wanted: &[u8]) -> bool {
    bytes.windows(wanted.len()).any(|part| part == wanted)
}

fn language(name: &str, bytes: &[u8]) -> PackResult<Language> {
    let first = bytes
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let script = first.starts_with(b"#!");
    let ending = extension(name).unwrap_or_default().to_ascii_lowercase();
    if ending == "py" || (script && holds(first, b"python")) {
        return Ok(Language::Python);
    }
    if matches!(ending.as_str(), "js" | "mjs" | "cjs") || (script && holds(first, b"node")) {
        return Ok(Language::Javascript);
    }
    if !runs_here(bytes) {
        return Err(PackError::unsupported(
            "this is no program for this computer, and no Python or JavaScript file",
        )
        .at("/target"));
    }
    Ok(if holds(bytes, b"LLVMFuzzerTestOneInput") {
        Language::Fuzzer
    } else {
        Language::Native
    })
}

fn write(path: &Path, bytes: &[u8]) -> PackResult<()> {
    std::fs::write(path, bytes).map_err(|error| io(&error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| io(&error))?;
    }
    Ok(())
}

pub struct Target {
    folders: Folders,
    pub language: Language,
    pub setup: Setup,
    /// Name of the file that the program reads.
    input_name: String,
    program: PathBuf,
    /// Sanitizers reserve terabytes of addresses without using them.
    sparse: bool,
    gdb: Option<PathBuf>,
    /// Texts in the program that an input may have to contain.
    pub words: Vec<Vec<u8>>,
}

impl Target {
    /// Copies the program out of the request, with the files that belong next to it.
    pub fn prepare(host: &dyn Host, request: &Request, setup: Setup) -> PackResult<Self> {
        let blob = request
            .blob("target")
            .ok_or_else(|| PackError::invalid("a program is needed").at("/target"))?;
        for (name, value) in &setup.env {
            if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                return Err(PackError::invalid("this is no environment variable").at("/env"));
            }
        }
        if setup.args.iter().any(|arg| arg.contains('\0')) {
            return Err(PackError::invalid("an argument holds a zero byte").at("/args"));
        }
        pack_confine::shield().map_err(|error| confined(&error))?;
        let name = file_name(blob)?;
        let bytes = read_all(host, blob, LARGEST_PROGRAM)?;
        let language = language(&name, &bytes)?;
        let folders = Folders::make()?;
        let home = folders.0.join("program");
        std::fs::create_dir(&home).map_err(|error| io(&error))?;
        let native = matches!(language, Language::Native | Language::Fuzzer);
        let own = if native {
            format!("target{}", std::env::consts::EXE_SUFFIX)
        } else {
            name
        };
        let program = home.join(&own);
        write(&program, &bytes)?;
        for blob in request.blobs.iter().filter(|blob| blob.slot == "support") {
            let name = file_name(blob)?;
            if name == own {
                return Err(
                    PackError::invalid(format!("two files are named `{name}`")).at("/support")
                );
            }
            let bytes = read_all(host, blob, LARGEST_SUPPORT)?;
            if native && is_debug_file(&bytes) {
                let place = home.join("target.dSYM/Contents/Resources/DWARF");
                std::fs::create_dir_all(&place).map_err(|error| io(&error))?;
                write(&place.join(&own), &bytes)?;
            } else {
                write(&home.join(name), &bytes)?;
            }
        }
        let input_name = request
            .blob("input")
            .and_then(|blob| extension(&blob.name))
            .map_or_else(|| "input".to_owned(), |ending| format!("input.{ending}"));
        Ok(Self {
            language,
            setup,
            input_name,
            program,
            sparse: language == Language::Javascript
                || (native && (holds(&bytes, b"__asan_init") || holds(&bytes, b"Go build"))),
            gdb: if native { find_program(&["gdb"]) } else { None },
            words: crate::mutate::words(&bytes),
            folders,
        })
    }

    /// The folder of the program, as it can stand in a message.
    pub fn home(&self) -> String {
        format!(
            "{}{}",
            self.folders.0.join("program").display(),
            std::path::MAIN_SEPARATOR
        )
    }

    /// Makes the folders of a lane empty again and puts the input there.
    fn lane(&self, lane: usize, input: &[u8]) -> PackResult<(PathBuf, PathBuf)> {
        let root = self.folders.0.join(format!("lane-{lane}"));
        let (work, given) = (root.join("work"), root.join("input"));
        if work.exists() {
            std::fs::remove_dir_all(&work).map_err(|error| io(&error))?;
        }
        std::fs::create_dir_all(&work).map_err(|error| io(&error))?;
        std::fs::create_dir_all(&given).map_err(|error| io(&error))?;
        let file = given.join(&self.input_name);
        std::fs::write(&file, input).map_err(|error| io(&error))?;
        Ok((work, file))
    }

    fn arguments(&self, file: &Path) -> Vec<OsString> {
        let mut args: Vec<OsString> = Vec::new();
        let feeds_file = self.setup.feed == Feed::File || self.language == Language::Fuzzer;
        let mut named = false;
        for arg in &self.setup.args {
            if feeds_file && arg.contains("{input}") {
                named = true;
                args.push(arg.replace("{input}", &file.display().to_string()).into());
            } else {
                args.push(arg.into());
            }
        }
        if feeds_file && !named {
            args.push(file.into());
        }
        args
    }

    fn environment(&self, work: &Path) -> Vec<(OsString, OsString)> {
        let home = work.as_os_str().to_owned();
        let mut env: Vec<(OsString, OsString)> = [
            ("LC_ALL", "C.UTF-8"),
            ("TZ", "UTC"),
            ("PYTHONHASHSEED", "0"),
            ("RUST_BACKTRACE", "1"),
            ("GOTRACEBACK", "single"),
            (
                "ASAN_OPTIONS",
                "detect_leaks=0:abort_on_error=0:handle_abort=0",
            ),
            ("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1"),
        ]
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect();
        for name in ["HOME", "TMPDIR", "TMP", "TEMP"] {
            env.push((name.into(), home.clone()));
        }
        if let Some(symbolizer) = self
            .sparse
            .then(|| find_program(&["llvm-symbolizer", "llvm-symbolizer-18"]))
            .flatten()
        {
            env.push(("ASAN_SYMBOLIZER_PATH".into(), symbolizer.into()));
        }
        for (name, value) in &self.setup.env {
            env.retain(|(known, _)| known != name.as_str());
            env.push((name.into(), value.into()));
        }
        env
    }

    fn limits(&self) -> Limits {
        Limits {
            cpu_ms: self.setup.cpu_ms,
            wall_ms: self.setup.wall_ms,
            memory_mib: self.setup.memory_mib,
            processes: self.setup.processes,
            disk_mib: 64,
            output_bytes: 1024 * 1024,
        }
    }

    /// Describes one run with this input. Lanes run at the same time without seeing each other.
    pub fn spec(&self, lane: usize, input: &[u8]) -> PackResult<Spec> {
        let (work, file) = self.lane(lane, input)?;
        let mut args = self.arguments(&file);
        let program = match self.language {
            Language::Native | Language::Fuzzer => self.program.clone(),
            Language::Python => {
                let mut all: Vec<OsString> = ["-s", "-B", "-X", "utf8", "-X", "faulthandler"]
                    .map(OsString::from)
                    .into();
                all.push(self.program.clone().into());
                all.append(&mut args);
                args = all;
                interpreter(&["python3", "python"], "Python 3")?
            }
            Language::Javascript => {
                let mut all: Vec<OsString> = vec!["--no-warnings".into()];
                all.push(self.program.clone().into());
                all.append(&mut args);
                args = all;
                interpreter(&["node", "nodejs"], "Node.js")?
            }
        };
        Ok(Spec {
            program,
            args,
            env: self.environment(&work),
            stdin: if self.setup.feed == Feed::Stdin {
                input.to_vec()
            } else {
                Vec::new()
            },
            read: vec![
                self.folders.0.join("program"),
                file.parent().unwrap_or(&file).to_path_buf(),
            ],
            write: vec![work.clone()],
            cwd: work,
            limits: self.limits(),
            purpose: Purpose::Program,
            sparse_memory: self.sparse,
        })
    }

    /// The same run under a debugger, which prints the stack at the crash.
    pub fn debugged(&self, lane: usize, input: &[u8]) -> PackResult<Option<Spec>> {
        let Some(gdb) = &self.gdb else {
            return Ok(None);
        };
        let mut spec = self.spec(lane, input)?;
        let start = if self.setup.feed == Feed::Stdin {
            format!("run < ../input/{}", self.input_name)
        } else {
            "run".to_owned()
        };
        let mut args: Vec<OsString> = ["-nx", "-q", "-batch"].map(OsString::from).into();
        for (flag, command) in [
            ("-iex", "set auto-load off"),
            ("-iex", "set debuginfod enabled off"),
            ("-iex", "set print frame-arguments none"),
            ("-ex", start.as_str()),
            ("-ex", "bt 40"),
            ("-ex", "kill"),
        ] {
            args.extend([OsString::from(flag), OsString::from(command)]);
        }
        args.push("--args".into());
        args.push(std::mem::replace(&mut spec.program, gdb.clone()).into());
        args.append(&mut spec.args);
        spec.args = args;
        spec.stdin = Vec::new();
        spec.purpose = Purpose::Debugger;
        spec.sparse_memory = true;
        spec.limits.memory_mib = spec.limits.memory_mib.max(1_024);
        spec.limits.cpu_ms += 20_000;
        spec.limits.wall_ms += 20_000;
        Ok(Some(spec))
    }
}

fn interpreter(names: &[&str], shown: &str) -> PackResult<PathBuf> {
    find_program(names).ok_or_else(|| {
        PackError::new(
            ErrorCode::Unavailable,
            format!("this computer has no {shown}, which the program needs"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_told_apart() -> PackResult<()> {
        assert_eq!(language("a.py", b"print(1)")?, Language::Python);
        assert_eq!(
            language("run", b"#!/usr/bin/env python3\n")?,
            Language::Python
        );
        assert_eq!(language("a.mjs", b"")?, Language::Javascript);
        assert!(language("a.sh", b"#!/bin/sh\n").is_err());
        assert!(language("report.docx", b"PK\x03\x04").is_err());
        Ok(())
    }

    #[test]
    fn a_debug_file_is_told_from_a_program() {
        let head = |kind: u8| {
            let mut bytes = vec![
                0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 0, 0, 0, 0, kind, 0, 0, 0,
            ];
            bytes.resize(64, 0);
            bytes
        };
        assert!(is_debug_file(&head(10)));
        assert!(!is_debug_file(&head(2)));
        assert!(!is_debug_file(&[0xcf, 0xfa, 0xed, 0xfe]));
    }

    #[test]
    fn only_plain_endings_are_kept() {
        assert_eq!(extension("보고서.json"), Some("json"));
        assert_eq!(extension("a.tar.gz"), Some("gz"));
        assert_eq!(extension(".hidden"), None);
        assert_eq!(extension("a.b c"), None);
    }
}
