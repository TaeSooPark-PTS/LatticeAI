//! Looks for inputs that crash the program.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use pack_confine::{run_with, Ending, Stop};

use crate::judge::{Crash, Judge};
use crate::mutate::{mutate, way, Random};
use crate::target::{confined, io, Language};

/// Inputs of one batch. It does not depend on the computer, so the same seed tries the same inputs
/// everywhere.
const BATCH: u64 = 16;
const MOST_SEEDS: usize = 4_000;

pub struct Budget {
    pub runs: u64,
    pub deadline: Instant,
    pub seconds: u64,
    pub most_crashes: usize,
    pub longest: usize,
}

#[derive(Debug, Clone)]
pub struct Found {
    pub crash: Crash,
    pub input: Vec<u8>,
    pub times: u64,
}

#[derive(Debug, Default)]
pub struct Search {
    pub found: Vec<Found>,
    pub runs: u64,
    /// Different ways through the program that its output showed.
    pub ways: usize,
    pub finished: bool,
}

impl Search {
    fn note(&mut self, crash: Crash, input: &[u8]) {
        let signature = crash.signature();
        match self
            .found
            .iter_mut()
            .find(|found| found.crash.signature() == signature)
        {
            Some(found) => {
                found.times += 1;
                if input.len() < found.input.len() {
                    found.input = input.to_vec();
                    found.crash = crash;
                }
            }
            None => self.found.push(Found {
                crash,
                input: input.to_vec(),
                times: 1,
            }),
        }
    }
}

/// Changes the examples in many ways and keeps every changed one that behaves in a new way.
pub fn search(
    judge: &Judge<'_>,
    host: &dyn Host,
    mut seeds: Vec<Vec<u8>>,
    seed: u64,
    budget: &Budget,
) -> PackResult<Search> {
    let mut search = Search::default();
    let mut ways = BTreeSet::new();
    let words = &judge.target.words;
    if seeds.is_empty() {
        seeds = [&b""[..], b"0", b"a", b"{}", b"a=1\n"]
            .iter()
            .map(|seed| seed.to_vec())
            .collect();
    }
    let mut batch = seeds.clone();
    seeds.clear();
    let first = batch.clone();
    loop {
        let seen = judge.see(&batch)?;
        search.runs += batch.len() as u64;
        for (input, seen) in batch.iter().zip(seen) {
            if let Some(crash) = seen.crash {
                search.note(crash, input);
                continue;
            }
            let code = match seen.finished.ending {
                Ending::Exit(code) => code.to_string(),
                Ending::Signal(number) => format!("signal {number}"),
            };
            let new = ways.insert(way(&code, &seen.finished.stdout, &seen.finished.stderr));
            if new && seeds.len() < MOST_SEEDS {
                seeds.push(input.clone());
            }
        }
        search.ways = ways.len();
        if search.found.len() >= budget.most_crashes {
            break;
        }
        if search.runs >= budget.runs {
            search.finished = true;
            break;
        }
        if Instant::now() >= budget.deadline {
            break;
        }
        let done = search.runs.saturating_mul(900) / budget.runs.max(1);
        host.progress(
            u32::try_from(done).unwrap_or(900),
            &format!("{} runs, {} crashes", search.runs, search.found.len()),
        );
        let old = if seeds.is_empty() { &first } else { &seeds };
        batch = (0..BATCH.min(budget.runs - search.runs))
            .map(|at| {
                let mut random = Random::new(seed, search.runs + at);
                mutate(&mut random, old, words, budget.longest)
            })
            .collect();
    }
    Ok(search)
}

/// Lets the fuzzer that is built into the program do the search. It sees which code runs, so it
/// gets much further than changing inputs blindly.
pub fn built_in(
    judge: &Judge<'_>,
    host: &dyn Host,
    seeds: &[Vec<u8>],
    seed: u64,
    budget: &Budget,
) -> PackResult<Search> {
    let target = judge.target;
    debug_assert_eq!(target.language, Language::Fuzzer);
    let mut search = Search::default();
    let lanes = u64::try_from(Judge::lanes()).unwrap_or(1);
    let mut specs = Vec::new();
    for lane in 0..Judge::lanes() {
        let mut spec = target.spec(lane, b"")?;
        let corpus = spec.cwd.join("corpus");
        std::fs::create_dir(&corpus).map_err(|error| io(&error))?;
        for (at, seed) in seeds.iter().enumerate() {
            std::fs::write(corpus.join(format!("seed-{at}")), seed).map_err(|error| io(&error))?;
        }
        let number = (seed.wrapping_add(lane as u64) & 0x7fff_ffff).max(1);
        let one = target.setup.wall_ms.div_ceil(1_000);
        spec.args = target.setup.args.iter().map(OsString::from).collect();
        spec.args.extend(
            [
                format!("-seed={number}"),
                format!("-runs={}", budget.runs / lanes),
                format!("-max_total_time={}", budget.seconds),
                format!("-max_len={}", budget.longest),
                format!("-timeout={one}"),
                format!("-rss_limit_mb={}", target.setup.memory_mib),
                "-artifact_prefix=./".to_owned(),
                "-print_final_stats=1".to_owned(),
                "corpus".to_owned(),
            ]
            .map(OsString::from),
        );
        spec.stdin = Vec::new();
        spec.limits.cpu_ms = (budget.seconds + one + 10) * 1_000;
        spec.limits.wall_ms = spec.limits.cpu_ms;
        spec.limits.memory_mib += 256;
        specs.push(spec);
    }
    let stop = std::sync::atomic::AtomicBool::new(false);
    let ends: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = specs
            .iter()
            .map(|spec| {
                let stop = &stop;
                scope.spawn(move || {
                    run_with(spec, &|| stop.load(std::sync::atomic::Ordering::Relaxed))
                })
            })
            .collect();
        while runs.iter().any(|run| !run.is_finished()) {
            if host.cancelled() {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        runs.into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect()
    });
    if stop.into_inner() {
        return Err(PackError::new(ErrorCode::Cancelled, "stopped on request"));
    }
    let mut inputs: BTreeSet<Vec<u8>> = BTreeSet::new();
    search.finished = true;
    for (spec, end) in specs.iter().zip(ends) {
        let done = end
            .map_err(|_| PackError::internal("a run ended without an answer"))?
            .map_err(|error| confined(&error))?;
        search.finished &= !matches!(done.stop, Some(Stop::Cpu | Stop::Wall));
        let text = String::from_utf8_lossy(&done.stderr).into_owned();
        search.runs += text
            .lines()
            .find_map(|line| line.strip_prefix("stat::number_of_executed_units:"))
            .and_then(|count| count.trim().parse::<u64>().ok())
            .unwrap_or_default();
        search.ways += text
            .lines()
            .rev()
            .find_map(|line| line.split(" cov: ").nth(1))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<usize>().ok())
            .unwrap_or_default();
        for entry in std::fs::read_dir(&spec.cwd).map_err(|error| io(&error))? {
            let path = entry.map_err(|error| io(&error))?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let is_find = ["crash-", "oom-", "timeout-", "leak-"]
                .iter()
                .any(|start| name.starts_with(start));
            if is_find && path.is_file() {
                inputs.insert(std::fs::read(&path).map_err(|error| io(&error))?);
            }
        }
    }
    let inputs: Vec<Vec<u8>> = inputs.into_iter().collect();
    for (input, seen) in inputs.iter().zip(judge.see(&inputs)?) {
        if let Some(crash) = seen.crash {
            search.note(crash, input);
        }
    }
    search.found.truncate(budget.most_crashes);
    Ok(search)
}
