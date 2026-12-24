//! Runs a program with an input that crashes it, makes that input as small as possible, looks for
//! more such inputs, and writes unit tests from them. Every run happens inside the sandbox of
//! `pack-confine`, with hard limits on processor time, memory, processes, disk and output. When
//! this computer has no sandbox, nothing runs.

mod fixture;
mod judge;
mod minimize;
mod mutate;
mod search;
mod target;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    input, read_all, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Proposal,
    ProposalTarget, Request,
};
use pack_mask::{kinds_in, Masker};
use pack_trace::Frame;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::judge::{readable, Crash, Judge, Seen, MOST_LANES};
use crate::minimize::Minimizer;
use crate::search::Budget;
use crate::target::{extension, Language, Setup, Target};

const LARGEST_INPUT: u64 = 16 * 1024 * 1024;
const MOST_FRAMES: usize = 40;
/// Most of the program's own words that an answer carries.
const LONGEST_EXCERPT: usize = 4_000;

#[derive(Debug, Default)]
pub struct FuzzRepro;

fn three() -> usize {
    3
}

#[derive(Deserialize)]
struct Reproduce {
    #[serde(flatten)]
    setup: Setup,
    #[serde(default = "three")]
    runs: usize,
}

#[derive(Deserialize)]
struct Minimize {
    #[serde(flatten)]
    setup: Setup,
    #[serde(default = "two_thousand")]
    runs: u64,
    #[serde(default = "minute")]
    seconds: u64,
}

fn two_thousand() -> u64 {
    2_000
}

fn minute() -> u64 {
    60
}

#[derive(Deserialize)]
struct Fuzz {
    #[serde(flatten)]
    setup: Setup,
    #[serde(default = "two_thousand")]
    runs: u64,
    #[serde(default = "minute")]
    seconds: u64,
    #[serde(default = "ten")]
    most_crashes: usize,
    #[serde(default = "four_thousand")]
    longest: usize,
    #[serde(default = "yes")]
    minimize: bool,
}

fn ten() -> usize {
    10
}

fn four_thousand() -> usize {
    4_096
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    setup: Setup,
    #[serde(flatten)]
    wish: fixture::Wish,
}

fn answer(body: Value) -> Outcome {
    Outcome::json(body)
}

fn given(host: &dyn Host, request: &Request) -> PackResult<Vec<u8>> {
    let blob = request
        .blob("input")
        .ok_or_else(|| PackError::invalid("the input of the program is needed").at("/input"))?;
    read_all(host, blob, LARGEST_INPUT)
}

/// The ending for a file with an input of this kind.
fn ending(request: &Request, bytes: &[u8]) -> String {
    request
        .blob("input")
        .and_then(|blob| extension(&blob.name))
        .map_or_else(
            || {
                if minimize::is_text(bytes) {
                    "txt"
                } else {
                    "bin"
                }
                .to_owned()
            },
            str::to_owned,
        )
}

fn shown(crash: &Crash, masker: &mut Masker) -> Value {
    let frames: Vec<Frame> = crash
        .frames
        .iter()
        .take(MOST_FRAMES)
        .map(|frame| Frame {
            file: frame.file.as_ref().map(|file| masker.text(file)),
            ..frame.clone()
        })
        .collect();
    json!({
        "kind": crash.kind,
        "place": crash.place,
        "message": masker.text(&crash.message),
        "frames": frames,
    })
}

/// The end of what the program printed, which is where the crash stands.
fn excerpt(target: &Target, seen: &Seen, masker: &mut Masker) -> String {
    let text = readable(target, &seen.finished.stderr);
    let start = text
        .char_indices()
        .rev()
        .nth(LONGEST_EXCERPT)
        .map_or(0, |(at, _)| at);
    masker.text(text.get(start..).unwrap_or(&text))
}

fn private_kinds(bytes: &[u8]) -> Vec<&'static str> {
    let text = String::from_utf8_lossy(bytes);
    let mut kinds: Vec<&'static str> = kinds_in(&text)
        .into_iter()
        .map(|kind| kind.name())
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

fn no_crash() -> PackError {
    PackError::new(
        ErrorCode::NotFound,
        "the program does not crash with this input; if it reports failures with its exit code, turn on `failing_exit`",
    )
    .at("/input")
}

fn reproduce(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wish: Reproduce = input(request)?;
    let bytes = given(host, request)?;
    let target = Target::prepare(host, request, wish.setup)?;
    let judge = Judge::new(&target, host);
    let runs = wish.runs.max(1);
    let seen = judge.see(&vec![bytes; runs])?;
    let mut signatures: BTreeMap<String, u64> = BTreeMap::new();
    for crash in seen.iter().filter_map(|seen| seen.crash.as_ref()) {
        *signatures.entry(crash.signature()).or_default() += 1;
    }
    let crashes: u64 = signatures.values().sum();
    let first = seen.iter().find(|seen| seen.crash.is_some());
    let mut masker = Masker::new();
    let limit = first
        .and_then(|seen| seen.finished.stop)
        .map(pack_confine::Stop::name);
    let excerpt = first
        .or_else(|| seen.first())
        .map(|seen| excerpt(&target, seen, &mut masker))
        .unwrap_or_default();
    let crash = first
        .and_then(|seen| seen.crash.as_ref())
        .map(|crash| shown(crash, &mut masker));
    Ok(answer(json!({
        "crashed": crashes > 0,
        "same_every_time": signatures.len() <= 1 && (crashes == 0 || crashes == runs as u64),
        "runs": runs,
        "crashes": crashes,
        "signatures": signatures
            .iter()
            .map(|(signature, times)| json!({"signature": signature, "times": times}))
            .collect::<Vec<_>>(),
        "crash": crash,
        "limit": limit,
        "error_output": excerpt,
        "sandbox": pack_confine::shield().map(|shield| shield.kind).unwrap_or("none"),
    })))
}

struct Small {
    crash: Crash,
    input: Vec<u8>,
    runs: u64,
    spent: bool,
    steady: bool,
}

/// Shrinks one crashing input. A candidate counts only when it shows the same crash.
fn shrink(
    judge: &Judge<'_>,
    host: &dyn Host,
    input: &[u8],
    most_runs: u64,
    deadline: Instant,
) -> PackResult<Small> {
    let first = judge.see(&vec![input.to_vec(); 3])?;
    let crash = first
        .iter()
        .find_map(|seen| seen.crash.clone())
        .ok_or_else(no_crash)?;
    let signature = crash.signature();
    let shows = |seen: &Seen| {
        seen.crash
            .as_ref()
            .is_some_and(|crash| crash.signature() == signature)
    };
    let steady = first.iter().all(shows);
    let tries = if steady { 1 } else { 6 };
    let mut done = 0_u64;
    let mut oracle = |candidates: &[Vec<u8>]| {
        let mut answers = vec![false; candidates.len()];
        for _ in 0..tries {
            let open: Vec<usize> = (0..candidates.len())
                .filter(|at| answers.get(*at) == Some(&false))
                .collect();
            let inputs: Vec<Vec<u8>> = open
                .iter()
                .filter_map(|at| candidates.get(*at).cloned())
                .collect();
            for (at, seen) in open.iter().zip(judge.see(&inputs)?) {
                if let Some(answer) = answers.get_mut(*at) {
                    *answer = shows(&seen);
                }
            }
        }
        done += candidates.len() as u64;
        let part = done.saturating_mul(900) / most_runs.max(1);
        host.progress(
            u32::try_from(part.min(900)).unwrap_or(900),
            &format!("{done} runs"),
        );
        Ok(answers)
    };
    let mut minimizer = Minimizer::new(&mut oracle, MOST_LANES, most_runs, deadline);
    let small = minimizer.run(input)?;
    Ok(Small {
        crash,
        runs: minimizer.runs,
        spent: minimizer.spent,
        input: small,
        steady,
    })
}

fn deadline(seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(seconds)
}

fn minimize(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wish: Minimize = input(request)?;
    let bytes = given(host, request)?;
    let target = Target::prepare(host, request, wish.setup)?;
    let judge = Judge::new(&target, host);
    let small = shrink(&judge, host, &bytes, wish.runs, deadline(wish.seconds))?;
    let mut masker = Masker::new();
    let last = judge.see(&vec![small.input.clone(); 3])?;
    let again = last
        .iter()
        .filter(|seen| {
            seen.crash
                .as_ref()
                .is_some_and(|crash| crash.signature() == small.crash.signature())
        })
        .count();
    let name = format!("minimal-input.{}", ending(request, &bytes));
    let body = json!({
        "signature": small.crash.signature(),
        "crash": shown(&small.crash, &mut masker),
        "before_bytes": bytes.len(),
        "after_bytes": small.input.len(),
        "smallest": !small.spent,
        "same_every_time": small.steady && again == last.len(),
        "place_checked": small.crash.place.is_some(),
        "runs": small.runs,
        "preview": masker.text(&fixture::preview(&small.input)),
        "is_text": minimize::is_text(&small.input),
        "private": private_kinds(&small.input),
        "file": name,
    });
    Ok(answer(body).with_file(&name, "application/octet-stream", small.input))
}

fn fuzz(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wish: Fuzz = input(request)?;
    let mut seeds = Vec::new();
    for blob in request
        .blobs
        .iter()
        .filter(|blob| matches!(blob.slot.as_str(), "seeds" | "input"))
    {
        let mut seed = read_all(host, blob, LARGEST_INPUT)?;
        seed.truncate(wish.longest);
        seeds.push(seed);
    }
    let target = Target::prepare(host, request, wish.setup)?;
    let judge = Judge::new(&target, host);
    let budget = Budget {
        runs: wish.runs,
        deadline: deadline(wish.seconds),
        seconds: wish.seconds,
        most_crashes: wish.most_crashes,
        longest: wish.longest,
    };
    let search = if target.language == Language::Fuzzer {
        search::built_in(&judge, host, &seeds, request.seed, &budget)?
    } else {
        search::search(&judge, host, seeds, request.seed, &budget)?
    };
    let mut masker = Masker::new();
    let mut crashes = Vec::new();
    let mut files = Vec::new();
    let share = wish
        .seconds
        .div_ceil(search.found.len().max(1) as u64)
        .max(5);
    for (at, found) in search.found.iter().enumerate() {
        let (input, smallest) = if wish.minimize {
            match shrink(&judge, host, &found.input, 1_000, deadline(share)) {
                Ok(small) => (small.input, !small.spent),
                Err(error) if error.code == ErrorCode::NotFound => (found.input.clone(), false),
                Err(error) => return Err(error),
            }
        } else {
            (found.input.clone(), false)
        };
        let ending = if minimize::is_text(&input) {
            "txt"
        } else {
            "bin"
        };
        let name = format!("crash-{}.{ending}", at + 1);
        crashes.push(json!({
            "signature": found.crash.signature(),
            "crash": shown(&found.crash, &mut masker),
            "times": found.times,
            "bytes": input.len(),
            "smallest": smallest,
            "preview": masker.text(&fixture::preview(&input)),
            "file": name,
        }));
        files.push((name, input));
    }
    let mut outcome = answer(json!({
        "crashes": crashes,
        "runs": search.runs,
        "ways": search.ways,
        "all_runs_done": search.finished,
        "engine": if target.language == Language::Fuzzer { "libfuzzer" } else { "mutation" },
        "seed": request.seed,
    }));
    for (name, input) in files {
        outcome = outcome.with_file(&name, "application/octet-stream", input);
    }
    Ok(outcome)
}

fn make_fixture(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let Fixture { setup, mut wish } = input(request)?;
    let bytes = given(host, request)?;
    let mut crash = None;
    if request.blob("target").is_some() {
        let target = Target::prepare(host, request, setup)?;
        let seen = Judge::new(&target, host).see(&vec![bytes.clone(); 5])?;
        let mut signatures: Vec<Option<String>> = seen
            .iter()
            .map(|seen| seen.crash.as_ref().map(Crash::signature))
            .collect();
        signatures.dedup();
        match signatures.as_slice() {
            [Some(signature)] => crash = Some(signature.clone()),
            [None] => return Err(no_crash()),
            _ => {
                return Err(PackError::new(
                    ErrorCode::Conflict,
                    "the program does not end the same way every time, so a test with this input would not be reliable",
                )
                .at("/input"))
            }
        }
    }
    if wish.crash.is_none() {
        wish.crash.clone_from(&crash);
    }
    let files = fixture::write(&wish, &bytes, &ending(request, &bytes))?;
    let summary = if request.locale.starts_with("ko") {
        "비정상 종료를 다시 확인하는 테스트 추가"
    } else {
        "Add a test for this crash"
    };
    let mut outcome = answer(json!({
        "files": files
            .iter()
            .map(|file| json!({"path": file.path, "file": file.saved(), "bytes": file.bytes.len()}))
            .collect::<Vec<_>>(),
        "checked": crash.is_some(),
        "signature": crash,
        "private": private_kinds(&bytes),
    }));
    for file in files {
        outcome.proposals.push(Proposal {
            target: ProposalTarget::NewFile(file.path.clone()),
            format: "file".to_owned(),
            patch: json!({"file": file.saved()}),
            summary: summary.to_owned(),
            evidence: Vec::new(),
        });
        outcome = outcome.with_file(&file.saved(), file.media_type, file.bytes);
    }
    Ok(outcome)
}

impl Pack for FuzzRepro {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "reproduce" => reproduce(host, request),
            "minimize" => minimize(host, request),
            "fuzz" => fuzz(host, request),
            "fixture" => make_fixture(host, request),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
