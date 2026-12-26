//! Whether a test notices a defect in the code it is about.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lattice_code_grammar::CodeLanguage;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::mutants::{mutants, Mutant};
use super::programs::{self, Program};
use super::project::{closure, is_test_path, Closure, Runner};
use super::{setup, text, CodeBench, Job, Scratch};
use crate::tools::sandbox::{ToolError, Workspace};

const PYTHON_RUNNER: &str = include_str!("runner.py");
const BASELINE_LIMIT: Duration = Duration::from_secs(20);
const SHORTEST_LIMIT: Duration = Duration::from_secs(2);
const TOTAL_LIMIT: Duration = Duration::from_secs(60);
const MAX_MUTANTS: usize = 400;
const MAX_REPORT_BYTES: u64 = 1024 * 1024;

/// Why a test could be neither accepted nor rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unproven {
    /// Its language or its test library is not run here.
    Unsupported,
    /// The code it imports does not exist yet.
    CodeAbsent,
    /// It does not pass, or not each time, on the code as it is.
    Failing,
    /// It reaches its code in a way that is not followed, such as another program.
    CodeUnknown,
    /// Time ran out before every defect was tried.
    TimeUp,
    /// The sandbox is not available.
    NoSandbox,
}

/// What was found out about one test file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum TestProof {
    /// Every case failed for at least one defect.
    Proven {
        cases: usize,
        defects: usize,
    },
    /// These cases passed whatever was broken, so they check nothing.
    Weak {
        cases: Vec<String>,
        defects: usize,
    },
    Unproven {
        reason: Unproven,
    },
}

/// The cases a run reported, and whether each passed. A case that cannot be run here is nothing.
type Cases = BTreeMap<String, Option<bool>>;

struct Subject<'a> {
    folder: PathBuf,
    report: PathBuf,
    home: &'a Path,
    program: Program,
    runner: Runner,
    test: String,
}

impl Subject<'_> {
    fn args(&self) -> Vec<String> {
        match self.runner {
            Runner::Node => vec![
                "--test-reporter=tap".into(),
                format!("--test-reporter-destination={}", text(&self.report)),
                self.test.clone(),
            ],
            Runner::Python => vec![
                "-I".into(),
                "-B".into(),
                "-c".into(),
                PYTHON_RUNNER.into(),
                self.test.clone(),
                text(&self.report),
            ],
        }
    }

    /// Reads what the test wrote about itself. It wrote that, so it is not trusted to be a file.
    fn read(&self) -> Cases {
        let plain = std::fs::symlink_metadata(&self.report)
            .is_ok_and(|found| found.is_file() && found.len() <= MAX_REPORT_BYTES);
        let told = plain
            .then(|| std::fs::read(&self.report).ok())
            .flatten()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        match self.runner {
            Runner::Node => tap(&told),
            Runner::Python => told
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter_map(|line| Some((line["name"].as_str()?.into(), line["ok"].as_bool())))
                .collect(),
        }
    }
}

/// The innermost cases of a TAP report.
fn tap(report: &str) -> Cases {
    let mut names: Vec<String> = Vec::new();
    let mut parents = BTreeSet::new();
    let mut cases = Cases::new();
    for line in report.lines() {
        let depth = (line.len() - line.trim_start().len()) / 4;
        let line = line.trim_start();
        if let Some(name) = line.strip_prefix("# Subtest: ") {
            names.truncate(depth);
            parents.insert(names.join(" > "));
            names.push(name.to_string());
            continue;
        }
        let passed = match (line.strip_prefix("ok "), line.strip_prefix("not ok ")) {
            (Some(rest), _) => (rest, true),
            (_, Some(rest)) => (rest, false),
            _ => continue,
        };
        if names.len() <= depth {
            continue;
        }
        let name = names[..=depth].join(" > ");
        let skipped = passed.0.contains(" # SKIP") || passed.0.contains(" # TODO");
        if !parents.contains(&name) && !skipped {
            cases.insert(name, Some(passed.1));
        }
    }
    cases
}

fn unproven(reason: Unproven) -> TestProof {
    TestProof::Unproven { reason }
}

fn runner_of(path: &str) -> Option<Runner> {
    match CodeLanguage::from_filename(path)? {
        CodeLanguage::JavaScript | CodeLanguage::TypeScript => Some(Runner::Node),
        CodeLanguage::Python => Some(Runner::Python),
        _ => None,
    }
}

fn write_all(folder: &Path, files: &Closure) -> Result<(), ToolError> {
    for (path, content) in &files.files {
        let target = folder.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(setup)?;
        }
        std::fs::write(target, content).map_err(setup)?;
    }
    Ok(())
}

/// Defects of every file under test, spread out so that the first few already cover much of it.
fn defects(test: &Path, files: &Closure) -> Vec<(PathBuf, Mutant)> {
    let all: Vec<(PathBuf, Mutant)> = files
        .files
        .iter()
        .filter(|(path, _)| path.as_path() != test && !is_test_path(&path.to_string_lossy()))
        .filter_map(|(path, content)| {
            let language = CodeLanguage::from_path(&path.to_string_lossy())?;
            let runs = !matches!(language, CodeLanguage::Json);
            runs.then(|| mutants(language, content))
                .map(|found| found.into_iter().map(move |mutant| (path.clone(), mutant)))
        })
        .flatten()
        .collect();
    const STRIDE: usize = 7;
    (0..STRIDE)
        .flat_map(|from| all.iter().skip(from).step_by(STRIDE).cloned())
        .collect()
}

impl CodeBench {
    /// Tries `content` as the test at `path` on the code as it is, and on copies of that code
    /// with one defect each.
    pub async fn prove(
        &self,
        workspace: &Workspace,
        path: &str,
        content: &str,
    ) -> Result<TestProof, ToolError> {
        let Some(runner) = runner_of(path) else {
            return Ok(unproven(Unproven::Unsupported));
        };
        let program = match runner {
            Runner::Node => programs::node(workspace.root()),
            Runner::Python => programs::python(workspace.root()),
        };
        let Some(program) = program else {
            return Ok(unproven(Unproven::Unsupported));
        };
        let target = PathBuf::from(workspace.relative(&workspace.resolve(path)?));
        let (reading, test, written) = (workspace.clone(), target.clone(), content.to_string());
        let files = tokio::task::spawn_blocking(move || closure(&reading, &test, &written, runner))
            .await
            .map_err(setup)?;
        let Some(files) = files else {
            return Ok(unproven(Unproven::CodeUnknown));
        };
        if files.absent {
            return Ok(unproven(Unproven::CodeAbsent));
        }
        let scratch = Scratch::new(&self.scratch)?;
        let home = scratch.folder("home")?;
        let subject = Subject {
            folder: scratch.folder("project")?,
            report: home.join("report"),
            home: &home,
            program,
            runner,
            test: text(&target),
        };
        write_all(&subject.folder, &files)?;
        self.judge(&subject, &target, &files).await
    }

    async fn judge(
        &self,
        subject: &Subject<'_>,
        test: &Path,
        files: &Closure,
    ) -> Result<TestProof, ToolError> {
        let started = Instant::now();
        let (first, took) = self.try_out(subject, BASELINE_LIMIT).await?;
        let (second, _) = self.try_out(subject, BASELINE_LIMIT).await?;
        if first.is_empty() && files.open.is_some() {
            return Ok(unproven(Unproven::Unsupported));
        }
        if first.values().any(Option::is_none) {
            return Ok(unproven(Unproven::Unsupported));
        }
        if first.is_empty() || first != second || first.values().any(|ok| *ok != Some(true)) {
            return Ok(unproven(Unproven::Failing));
        }
        let every = defects(test, files);
        let mut asleep: BTreeSet<&String> = first.keys().collect();
        let (mut tried, mut complete) = (0, every.len() <= MAX_MUTANTS);
        let limit = (took * 4).max(SHORTEST_LIMIT);
        let mut unsure = BTreeSet::new();
        for (path, mutant) in every.iter().take(MAX_MUTANTS) {
            if asleep.is_empty() {
                break;
            }
            if started.elapsed() > TOTAL_LIMIT {
                complete = false;
                break;
            }
            let Some(original) = files.files.get(path) else {
                continue;
            };
            let target = subject.folder.join(path);
            std::fs::write(&target, mutant.apply(original)).map_err(setup)?;
            let (cases, _) = self.try_out(subject, limit).await?;
            std::fs::write(&target, original).map_err(setup)?;
            if cases.is_empty() {
                continue;
            }
            tried += 1;
            asleep.retain(|name| match cases.get(*name) {
                Some(passed) => *passed != Some(false),
                None => {
                    unsure.insert((*name).clone());
                    true
                }
            });
        }
        if asleep.is_empty() {
            return Ok(TestProof::Proven {
                cases: first.len(),
                defects: tried,
            });
        }
        let has_code = files.files.keys().any(|path| {
            path != test
                && CodeLanguage::from_path(&path.to_string_lossy()) != Some(CodeLanguage::Json)
                && runner_of(&path.to_string_lossy()).is_some()
        });
        if files.open.is_some() || (has_code && tried == 0) {
            return Ok(unproven(Unproven::CodeUnknown));
        }
        if !complete || asleep.iter().any(|name| unsure.contains(*name)) {
            return Ok(unproven(Unproven::TimeUp));
        }
        Ok(TestProof::Weak {
            cases: asleep.into_iter().cloned().collect(),
            defects: tried,
        })
    }

    async fn try_out(
        &self,
        subject: &Subject<'_>,
        limit: Duration,
    ) -> Result<(Cases, Duration), ToolError> {
        match std::fs::remove_file(&subject.report) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(setup(error)),
            _ => {}
        }
        let result = self
            .run(Job {
                program: &subject.program,
                args: subject.args(),
                cwd: &subject.folder,
                writable: Vec::new(),
                home: subject.home,
                limit,
                build: false,
            })
            .await?;
        Ok((subject.read(), Duration::from_millis(result.wall_ms)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_the_innermost_cases() {
        let report = "TAP version 13\n# Subtest: 합계\n    # Subtest: 더한다\n    ok 1 - 더한다\n      ---\n      ...\n    # Subtest: 음수\n    not ok 2 - 음수\n    1..2\nnot ok 1 - 합계\n# Subtest: 나중에\nok 2 - 나중에 # SKIP\n# Subtest: 곱한다\nok 3 - 곱한다\n1..3\n";
        assert_eq!(
            tap(report),
            Cases::from([
                ("합계 > 더한다".into(), Some(true)),
                ("합계 > 음수".into(), Some(false)),
                ("곱한다".into(), Some(true)),
            ])
        );
    }
}
