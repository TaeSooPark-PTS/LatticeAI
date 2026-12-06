use std::path::{Path, PathBuf};
use std::time::Duration;

use super::client::SampleOptions;
use super::engine::LlamaServerSpec;
use super::runner::{EngineChoice, RunConfig};
use super::workloads::WorkloadKind;

pub const USAGE: &str = "usage:
  perf_bench run (--base-url URL [--engine-kind KIND] | --llama-server BIN --model-file GGUF [--ctx N] [--engine-arg ARG]...)
                 [--draft-model GGUF --draft-sha256 HEX] [--model-id ID] [--workloads w1,chat-legacy,chat-turn,prefill,d1-legacy,d1-stable,d1-retry-legacy,d1-retry-stable,kv-restore,spec-code,needle-16k,needle-32k,rag-answers] [--repetitions N] [--max-tokens N] [--prefill-tokens N]
                 [--temperature T] [--seed N] [--thinking on|off] [--prompt-cache on|off] [--ballast-gib G | --target-ram-gib G] [--out DIR] [--api-key-env NAME] [--model-sha256 HEX]
                 [--no-bandwidth] [--ready-timeout-secs N] [--request-timeout-secs N] [--note TEXT]... [--session-nonce ID]
  perf_bench quality-feed MODEL_DIRECTORY SNAPSHOT_SHA256
  perf_bench schema
  perf_bench ballast (--gib G | --bytes N) [--seconds S]";

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Run(Box<RunConfig>),
    Ballast { bytes: u64, seconds: Option<u64> },
    QualityFeed { model: PathBuf, sha256: String },
    Help,
    Schema,
}

fn gib(flag: &str, input: &str) -> Result<u64, String> {
    let bytes = number::<f64>(flag, input)? * (1u64 << 30) as f64;
    if !bytes.is_finite() || bytes < 0.0 || bytes >= u64::MAX as f64 {
        return Err(format!("invalid memory size for {flag}"));
    }
    Ok(bytes as u64 / 8 * 8)
}

pub fn default_out_dir(cwd: &Path) -> PathBuf {
    let mut cursor = Some(cwd);
    while let Some(dir) = cursor {
        if dir.join(".git").exists() {
            return dir.join("output").join("perf");
        }
        cursor = dir.parent();
    }
    cwd.join("output").join("perf")
}

fn number<T: std::str::FromStr>(flag: &str, raw: &str) -> Result<T, String> {
    raw.parse::<T>()
        .map_err(|_| format!("invalid value for {flag}: '{raw}'"))
}

pub fn parse(
    args: Vec<String>,
    cwd: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Command, String> {
    let mut iter = args.into_iter();
    let Some(sub) = iter.next() else {
        return Ok(Command::Help);
    };
    let rest: Vec<String> = iter.collect();
    match sub.as_str() {
        "run" => parse_run(rest, cwd, env).map(|config| Command::Run(Box::new(config))),
        "ballast" => parse_ballast(rest),
        "quality-feed" => match rest.as_slice() {
            [model, sha256]
                if sha256.len() == 64 && sha256.bytes().all(|c| c.is_ascii_hexdigit()) =>
            {
                Ok(Command::QualityFeed {
                    model: cwd.join(model),
                    sha256: sha256.clone(),
                })
            }
            _ => Err("quality-feed requires a local model directory and its SHA-256".into()),
        },
        "schema" if rest.is_empty() => Ok(Command::Schema),
        "help" | "--help" | "-h" => Ok(Command::Help),
        other => Err(format!("unknown command '{other}'")),
    }
}

fn parse_ballast(args: Vec<String>) -> Result<Command, String> {
    let mut bytes = None;
    let mut seconds = None;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--gib" => bytes = Some(gib(&flag, &value)?),
            "--bytes" => bytes = Some(number::<u64>(&flag, &value)?),
            "--seconds" => seconds = Some(number::<u64>(&flag, &value)?),
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let bytes = bytes
        .filter(|bytes| *bytes > 0)
        .ok_or("ballast needs --gib or --bytes")?;
    if !bytes.is_multiple_of(8) {
        return Err("ballast byte count must be a multiple of eight".into());
    }
    Ok(Command::Ballast { bytes, seconds })
}

fn parse_run(
    args: Vec<String>,
    cwd: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<RunConfig, String> {
    let mut base_url = None;
    let mut engine_kind = "openai-compatible".to_string();
    let mut binary = None;
    let mut model_file = None;
    let mut ctx = 8192u32;
    let mut extra = Vec::new();
    let mut model_id = None;
    let mut workloads = "w1,prefill".to_string();
    let mut repetitions = 3u32;
    let mut options = SampleOptions {
        temperature: 0.0,
        seed: 42,
        max_tokens: 64,
        thinking: None,
        prompt_cache: true,
    };
    let mut prefill_tokens = 2048u32;
    let mut ballast_bytes = None;
    let mut target_ram = None;
    let mut out_dir = default_out_dir(cwd);
    let mut api_key = None;
    let mut expected_sha256 = None;
    let mut draft = None;
    let mut draft_sha256 = None;
    let mut measure_bandwidth = true;
    let mut ready_timeout = 600u64;
    let mut request_timeout = 600u64;
    let mut notes = Vec::new();
    let mut session_nonce = None;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        if flag == "--no-bandwidth" {
            measure_bandwidth = false;
            continue;
        }
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--base-url" => base_url = Some(value),
            "--engine-kind" => engine_kind = value,
            "--llama-server" => binary = Some(PathBuf::from(value)),
            "--model-file" => model_file = Some(PathBuf::from(value)),
            "--ctx" => ctx = number(&flag, &value)?,
            "--engine-arg" => extra.push(value),
            "--model-sha256" => expected_sha256 = Some(value),
            "--draft-model" => draft = Some(PathBuf::from(value)),
            "--draft-sha256" => draft_sha256 = Some(value),
            "--model-id" => model_id = Some(value),
            "--workloads" => workloads = value,
            "--repetitions" => repetitions = number(&flag, &value)?,
            "--max-tokens" => options.max_tokens = number(&flag, &value)?,
            "--prefill-tokens" => prefill_tokens = number(&flag, &value)?,
            "--temperature" => options.temperature = number(&flag, &value)?,
            "--seed" => options.seed = number(&flag, &value)?,
            "--thinking" => {
                options.thinking = match value.as_str() {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => return Err("--thinking takes on or off".into()),
                }
            }
            "--prompt-cache" => {
                options.prompt_cache = match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err("--prompt-cache takes on or off".into()),
                }
            }
            "--ballast-gib" => ballast_bytes = Some(gib(&flag, &value)?),
            "--target-ram-gib" => target_ram = Some(gib(&flag, &value)?),
            "--out" => out_dir = cwd.join(value),
            "--api-key-env" => {
                api_key = Some(
                    env(&value)
                        .ok_or_else(|| format!("environment variable {value} is not set"))?,
                )
            }
            "--ready-timeout-secs" => ready_timeout = number(&flag, &value)?,
            "--request-timeout-secs" => request_timeout = number(&flag, &value)?,
            "--note" => notes.push(value),
            "--session-nonce" => {
                if value.is_empty()
                    || value.len() > 32
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err("--session-nonce takes 1-32 letters, digits or dashes".into());
                }
                session_nonce = Some(value);
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    if model_file.is_some() != expected_sha256.is_some()
        || expected_sha256
            .as_ref()
            .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(
            "--model-file requires a matching --model-sha256 with 64 hexadecimal digits".into(),
        );
    }
    if draft.is_some() != draft_sha256.is_some()
        || draft_sha256
            .as_ref()
            .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        || (draft.is_some() && binary.is_none())
    {
        return Err(
            "--draft-model requires --llama-server and a matching --draft-sha256 with 64 hexadecimal digits"
                .into(),
        );
    }
    if repetitions == 0
        || options.max_tokens == 0
        || !options.temperature.is_finite()
        || options.temperature < 0.0
    {
        return Err(
            "repetitions and max-tokens must be positive and temperature must be finite".into(),
        );
    }
    let ballast_bytes = match (ballast_bytes, target_ram) {
        (Some(_), Some(_)) => return Err("choose --ballast-gib or --target-ram-gib".into()),
        (bytes, None) => bytes.unwrap_or(0),
        (None, Some(0)) => return Err("target memory must be positive".into()),
        (None, Some(target)) => lattice_sys::total_memory_bytes()
            .and_then(|total| total.checked_sub(target))
            .ok_or("target exceeds known physical memory")?,
    };
    let engine = match (base_url, binary) {
        (Some(_), Some(_)) => return Err("choose either --base-url or --llama-server".to_string()),
        (Some(base_url), None) => EngineChoice::Url {
            base_url,
            kind: engine_kind,
        },
        (None, Some(binary)) => {
            let model = model_file
                .clone()
                .ok_or("--llama-server needs --model-file")?;
            EngineChoice::LlamaServer(LlamaServerSpec {
                binary,
                log: out_dir.join("logs").join("llama-server.log"),
                model,
                ctx,
                extra,
                draft: draft.clone(),
                ready_timeout: Duration::from_secs(ready_timeout),
            })
        }
        (None, None) => return Err("run needs --base-url or --llama-server".to_string()),
    };
    let model_id = model_id
        .or_else(|| {
            model_file
                .as_ref()
                .and_then(|path| path.file_stem())
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "default".to_string());
    let workloads = workloads
        .split(',')
        .filter(|name| !name.trim().is_empty())
        .map(|name| WorkloadKind::parse(name, prefill_tokens))
        .collect::<Result<Vec<_>, _>>()?;
    if workloads.is_empty() {
        return Err("--workloads must name at least one workload".to_string());
    }
    Ok(RunConfig {
        engine,
        model_id,
        model_file,
        expected_sha256,
        draft_sha256,
        workloads,
        repetitions: repetitions.max(1),
        options,
        ballast_bytes,
        out_dir,
        api_key,
        request_timeout: Duration::from_secs(request_timeout),
        measure_bandwidth,
        notes,
        session_nonce,
    })
}
