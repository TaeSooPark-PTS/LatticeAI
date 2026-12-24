//! Runs the cells of a notebook inside the sandbox and reads back what each one did.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use lattice_pack_sdk::{read_all, ErrorCode, Host, PackError, PackResult, Request};
use pack_confine::{run_with, ConfineError, Finished, Limits, Purpose, Spec};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::hash;
use crate::python::Python;

const LARGEST_DATA: u64 = 2 * 1024 * 1024 * 1024;
const LARGEST_ANSWER: u64 = 1024 * 1024 * 1024;

const CODE: [(&str, &str); 8] = [
    ("__init__.py", ""),
    ("main.py", include_str!("../runner/main.py")),
    ("cells.py", include_str!("../runner/cells.py")),
    ("digest.py", include_str!("../runner/digest.py")),
    ("files.py", include_str!("../runner/files.py")),
    ("places.py", include_str!("../runner/places.py")),
    ("show.py", include_str!("../runner/show.py")),
    ("world.py", include_str!("../runner/world.py")),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub seed: u64,
    pub seconds: u64,
    pub memory_mib: u64,
    pub processes: u32,
    pub disk_mib: u64,
    pub python: Option<String>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            seed: 0,
            seconds: 600,
            memory_mib: 4_096,
            processes: 128,
            disk_mib: 2_048,
            python: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Reason {
    pub kind: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Read {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Write {
    pub name: String,
    pub hash: String,
    pub kind: String,
    pub blob: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Record {
    pub key: String,
    pub status: String,
    pub reasons: Vec<Reason>,
    pub reads: Vec<Read>,
    pub chance: bool,
    pub writes: Vec<Write>,
    pub outputs: Vec<Value>,
    pub ms: u64,
    pub hints: Vec<String>,
    pub notes: Vec<String>,
    pub error: Option<Value>,
    pub trace: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Planned {
    pub key: String,
    pub status: String,
    pub reasons: Vec<Reason>,
    pub uses: Vec<String>,
    pub sets: Vec<String>,
    pub hints: Vec<String>,
    pub problem: Option<(String, String)>,
}

#[derive(Debug, Deserialize)]
pub struct Plan {
    pub environment: Value,
    #[serde(default)]
    pub cells: Vec<Planned>,
}

pub struct Data {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

/// Folders of one action, made inside the work folder of the pack and removed after it.
struct Folders(PathBuf);

impl Folders {
    fn make() -> PackResult<Self> {
        let here = std::env::current_dir().map_err(|error| io(&error))?;
        let here = here.canonicalize().unwrap_or(here);
        for number in 0..1_000 {
            let root = here.join(format!("notebook-{}-{number}", std::process::id()));
            match std::fs::create_dir(&root) {
                Ok(()) => return Ok(Self(root)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io(&error)),
            }
        }
        Err(PackError::internal("no free folder for the notebook"))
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

/// A file name with its folders, when it stays inside the folder of the notebook.
fn inside(name: &str) -> PackResult<String> {
    let parts: Vec<&str> = name.split(['/', '\\']).collect();
    let plain = |part: &&str| {
        !part.is_empty()
            && *part != "."
            && *part != ".."
            && !part.contains([':', '\0'])
            && !part.contains(char::is_control)
    };
    if parts.len() > 20 || !parts.iter().all(plain) {
        return Err(PackError::invalid(format!(
            "`{name}` is no file name inside the notebook's folder"
        ))
        .at("/data"));
    }
    Ok(parts.join("/"))
}

/// Reads a file that a cell may have replaced with a link to somewhere else.
fn plain_file(path: &Path, most: u64) -> Option<Vec<u8>> {
    let about = std::fs::symlink_metadata(path).ok()?;
    (about.is_file() && about.len() <= most)
        .then(|| std::fs::read(path).ok())
        .flatten()
}

pub enum Ran {
    /// Every cell has its record.
    All(Vec<Record>),
    /// A kept value was missing, so the notebook has to run without them.
    Again,
}

pub struct Runner {
    folders: Folders,
    python: Python,
    setup: Setup,
    sources: Vec<String>,
    data: Vec<(Data, PathBuf)>,
    rounds: u32,
    round: PathBuf,
}

impl Runner {
    pub fn prepare(
        host: &dyn Host,
        request: &Request,
        setup: Setup,
        sources: Vec<String>,
    ) -> PackResult<Self> {
        pack_confine::shield().map_err(|error| confined(&error))?;
        let python = Python::find(setup.python.as_deref())?;
        let folders = Folders::make()?;
        let code = folders.0.join("runner/lattice_notebook");
        std::fs::create_dir_all(&code).map_err(|error| io(&error))?;
        for (name, text) in CODE {
            std::fs::write(code.join(name), text).map_err(|error| io(&error))?;
        }
        std::fs::write(
            folders.0.join("runner/start.py"),
            include_str!("../runner/start.py"),
        )
        .map_err(|error| io(&error))?;
        let given = folders.0.join("given");
        std::fs::create_dir(&given).map_err(|error| io(&error))?;
        let mut data: Vec<(Data, PathBuf)> = Vec::new();
        for (number, blob) in request
            .blobs
            .iter()
            .filter(|blob| blob.slot == "data")
            .enumerate()
        {
            let name = inside(&blob.name)?;
            if data.iter().any(|(known, _)| known.name == name) {
                return Err(PackError::invalid(format!("two files are named `{name}`")).at("/data"));
            }
            let bytes = read_all(host, blob, LARGEST_DATA)?;
            let path = given.join(number.to_string());
            std::fs::write(&path, &bytes).map_err(|error| io(&error))?;
            data.push((
                Data {
                    name,
                    sha256: hash(&bytes),
                    bytes: bytes.len() as u64,
                },
                path,
            ));
        }
        data.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        let round = folders.0.clone();
        Ok(Self {
            folders,
            python,
            setup,
            sources,
            data,
            rounds: 0,
            round,
        })
    }

    pub fn data(&self) -> impl Iterator<Item = &Data> {
        self.data.iter().map(|(data, _)| data)
    }

    pub fn into_data(self) -> Vec<Data> {
        self.data.into_iter().map(|(data, _)| data).collect()
    }

    /// A folder for the kept values of the next round.
    pub fn next_round(&mut self) -> PackResult<PathBuf> {
        self.rounds += 1;
        self.round = self.folders.0.join(format!("round-{}", self.rounds));
        let kept = self.round.join("kept");
        for name in ["kept", "work", "home", "out/blobs"] {
            std::fs::create_dir_all(self.round.join(name)).map_err(|error| io(&error))?;
        }
        for (data, path) in &self.data {
            let to = self.round.join("work").join(&data.name);
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder).map_err(|error| io(&error))?;
            }
            std::fs::copy(path, &to).map_err(|_| {
                PackError::invalid(format!("`{}` is a file and a folder", data.name)).at("/data")
            })?;
        }
        Ok(kept)
    }

    fn environment(&self) -> Vec<(OsString, OsString)> {
        let home = self.round.join("home").into_os_string();
        let mut env: Vec<(OsString, OsString)> = [
            ("LC_ALL", "C.UTF-8"),
            ("LANG", "C.UTF-8"),
            ("TZ", "UTC"),
            ("PYTHONHASHSEED", "0"),
            ("PYTHONUTF8", "1"),
            ("PYTHONDONTWRITEBYTECODE", "1"),
            ("MPLBACKEND", "agg"),
            ("SOURCE_DATE_EPOCH", "0"),
            ("OPENBLAS_NUM_THREADS", "1"),
            ("OMP_NUM_THREADS", "1"),
            ("MKL_NUM_THREADS", "1"),
            ("VECLIB_MAXIMUM_THREADS", "1"),
            ("NUMEXPR_NUM_THREADS", "1"),
            ("TF_DETERMINISTIC_OPS", "1"),
            ("CUBLAS_WORKSPACE_CONFIG", ":4096:8"),
        ]
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect();
        for name in ["HOME", "TMPDIR", "TMP", "TEMP", "MPLCONFIGDIR"] {
            env.push((name.into(), home.clone()));
        }
        if let Some(folder) = self.python.program.parent() {
            let mut folders = vec![folder.to_path_buf()];
            if cfg!(unix) {
                folders.extend(["/usr/bin", "/bin"].map(PathBuf::from));
            }
            if let Ok(path) = std::env::join_paths(folders) {
                env.push(("PATH".into(), path));
            }
        }
        env
    }

    fn start(
        &self,
        mode: &str,
        traces: &BTreeMap<String, Vec<Value>>,
        watch: &dyn Fn() -> bool,
    ) -> PackResult<Finished> {
        let job = json!({
            "cells": self.sources,
            "work": self.round.join("work"),
            "blobs": self.round.join("kept"),
            "out": self.round.join("out"),
            "traces": traces,
            "mode": mode,
            "seed": self.setup.seed,
        });
        let path = self.round.join("job.json");
        std::fs::write(&path, job.to_string()).map_err(|error| io(&error))?;
        let mut read = vec![
            self.folders.0.join("runner"),
            path.clone(),
            self.round.join("kept"),
        ];
        read.extend(self.python.read.iter().cloned());
        let wall_ms = self.setup.seconds.saturating_mul(1_000);
        let spec = Spec {
            program: self.python.program.clone(),
            args: vec![
                "-s".into(),
                "-B".into(),
                self.folders.0.join("runner/start.py").into(),
                path.into(),
            ],
            cwd: self.round.join("work"),
            env: self.environment(),
            stdin: Vec::new(),
            read,
            write: ["work", "home", "out"]
                .map(|name| self.round.join(name))
                .into(),
            limits: Limits {
                cpu_ms: wall_ms.saturating_mul(4),
                wall_ms,
                memory_mib: self.setup.memory_mib,
                processes: self.setup.processes,
                disk_mib: self.setup.disk_mib,
                output_bytes: 64 * 1024,
            },
            purpose: Purpose::Program,
            sparse_memory: true,
        };
        run_with(&spec, watch).map_err(|error| confined(&error))
    }

    fn head(&self, finished: &Finished) -> PackResult<Plan> {
        plain_file(&self.round.join("out/head.json"), LARGEST_ANSWER)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or_else(|| {
                if finished.stop.is_some() {
                    let (_, message) = ended_early(finished, &self.setup, false);
                    return PackError::new(
                        ErrorCode::LimitExceeded,
                        format!("before the first cell, {message}"),
                    );
                }
                let told = String::from_utf8_lossy(&finished.stderr);
                let last = told.lines().last().unwrap_or("Python did not start").trim();
                PackError::new(
                    ErrorCode::Unavailable,
                    format!("Python 3.9 or later is needed: {last}"),
                )
            })
    }

    /// Says which cells still hold, without running any of them.
    pub fn plan(&self, host: &dyn Host, traces: &BTreeMap<String, Vec<Value>>) -> PackResult<Plan> {
        let finished = self.start("plan", traces, &|| host.cancelled())?;
        stop_if_cancelled(host)?;
        self.head(&finished)
    }

    /// Runs every cell that has no kept result for what it reads now.
    pub fn run(
        &self,
        host: &dyn Host,
        traces: &BTreeMap<String, Vec<Value>>,
        korean: bool,
    ) -> PackResult<Ran> {
        let now = self.round.join("out/now");
        let at = || {
            plain_file(&now, 20)
                .and_then(|bytes| String::from_utf8(bytes).ok()?.parse::<usize>().ok())
                .unwrap_or(0)
                .min(self.sources.len() - 1)
        };
        let told = std::cell::Cell::new(usize::MAX);
        let watch = || {
            let cell = at();
            if told.replace(cell) != cell {
                let permille = u32::try_from(cell * 1_000 / self.sources.len()).unwrap_or(0);
                let message = if korean {
                    format!("셀 {} / {}", cell + 1, self.sources.len())
                } else {
                    format!("Cell {} of {}", cell + 1, self.sources.len())
                };
                host.progress(permille, &message);
            }
            host.cancelled()
        };
        let finished = self.start("run", traces, &watch)?;
        stop_if_cancelled(host)?;
        if finished.stop.is_none() && self.round.join("out/again").exists() {
            return Ok(Ran::Again);
        }
        self.head(&finished)?;
        let lines =
            plain_file(&self.round.join("out/cells.jsonl"), LARGEST_ANSWER).unwrap_or_default();
        let mut records: Vec<Record> = lines
            .split(|byte| *byte == b'\n')
            .map_while(|line| serde_json::from_slice(line).ok())
            .take(self.sources.len())
            .collect();
        if records.len() < self.sources.len() {
            let broken = plain_file(&self.round.join("out/broken"), 1024 * 1024);
            if let Some(told) = broken.filter(|_| finished.stop.is_none()) {
                return Err(PackError::internal(format!(
                    "the cells could not be followed: {}",
                    String::from_utf8_lossy(&told).trim()
                )));
            }
            let (name, message) = ended_early(&finished, &self.setup, korean);
            records.push(Record {
                status: "failed".into(),
                error: Some(json!({ "name": name, "message": message, "line": null })),
                outputs: vec![json!({ "output_type": "error", "ename": name, "evalue": message, "traceback": [message] })],
                ..Record::default()
            });
        }
        while records.len() < self.sources.len() {
            records.push(Record {
                status: "not_run".into(),
                ..Record::default()
            });
        }
        Ok(Ran::All(records))
    }

    /// The content of a value or file that a cell of the last round made.
    pub fn made(&self, name: &str) -> Option<Vec<u8>> {
        if name.len() != 64 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        plain_file(&self.round.join("out/blobs").join(name), LARGEST_ANSWER)
            .filter(|bytes| hash(bytes) == name)
    }
}

fn stop_if_cancelled(host: &dyn Host) -> PackResult<()> {
    if host.cancelled() {
        return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
    }
    Ok(())
}

/// Why the cells ended before the last one, for the cell that was running.
fn ended_early(finished: &Finished, setup: &Setup, korean: bool) -> (&'static str, String) {
    let Some(stop) = finished.stop else {
        if let pack_confine::Ending::Exit(code) = finished.ending {
            return (
                "Ended",
                if korean {
                    format!("이 셀이 Python을 끝냈습니다 (종료 코드 {code})")
                } else {
                    format!("This cell ended Python (exit code {code})")
                },
            );
        }
        let how = format!("{:?}", finished.ending);
        return (
            "Crashed",
            if korean {
                format!("이 셀에서 Python이 비정상 종료했습니다 ({how})")
            } else {
                format!("Python crashed in this cell ({how})")
            },
        );
    };
    let limit = match stop.name() {
        "wall" | "cpu" => (
            format!("{}초", setup.seconds),
            format!("{} seconds", setup.seconds),
        ),
        "memory" => (
            format!("메모리 {} MiB", setup.memory_mib),
            format!("{} MiB of memory", setup.memory_mib),
        ),
        "processes" => (
            format!("프로세스 {}개", setup.processes),
            format!("{} processes", setup.processes),
        ),
        "disk" => (
            format!("파일 {} MiB", setup.disk_mib),
            format!("{} MiB of files", setup.disk_mib),
        ),
        _ => ("출력".to_owned(), "output".to_owned()),
    };
    (
        "LimitExceeded",
        if korean {
            format!("한도({})를 넘어서 이 셀에서 멈췄습니다", limit.0)
        } else {
            format!("the notebook was stopped at the limit of {}", limit.1)
        },
    )
}
