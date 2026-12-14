use std::io::{BufRead, Read, Write};
use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value};

use super::quality::{needle, rag_cases, Case};

#[derive(Deserialize)]
struct Reply {
    case_id: String,
    text: String,
    prompt_tokens: u64,
    finish: String,
}

fn emit(out: &mut impl Write, value: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *out, value).map_err(|e| e.to_string())?;
    out.write_all(b"\n")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

fn exchange(
    input: &mut impl BufRead,
    out: &mut impl Write,
    name: &str,
    rep: u32,
    case: &Case,
) -> Result<(), String> {
    emit(
        out,
        &json!({"workload":name,"repetition":rep,"case_id":case.id,"messages":case.messages}),
    )?;
    let mut line = String::new();
    input
        .take(1 << 20)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if !line.ends_with('\n') {
        return Err("incomplete or oversized quality reply".into());
    }
    let reply: Reply = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if reply.case_id != case.id || reply.prompt_tokens == 0 {
        return Err(format!("invalid measurement for {}", case.id));
    }
    let score = case.score_reply(&reply.text, reply.prompt_tokens, Some(&reply.finish));
    emit(out, &json!({"score":score}))
}

pub fn run(
    path: &Path,
    sha256: &str,
    mut input: impl BufRead,
    mut out: impl Write,
) -> Result<(), String> {
    if !path.is_dir() {
        return Err("quality-feed needs a model snapshot directory".into());
    }
    let bytes = super::artifact::verified_size(path, sha256)?;
    let rag = rag_cases()?;
    let count = (rag.len() + 2) * 3;
    emit(
        &mut out,
        &json!({"model_sha256":sha256,"model_bytes":bytes,"hardware":lattice_sys::detect_for(Some(path)), "count":count, "seed":42, "max_tokens":128}),
    )?;
    for rep in 0..3 {
        for case in &rag {
            exchange(&mut input, &mut out, "rag-answers", rep, case)?;
        }
    }
    for (name, tokens) in [("needle-16k", 16384), ("needle-32k", 32768)] {
        for rep in 0..3 {
            exchange(&mut input, &mut out, name, rep, &needle(tokens, rep, 42))?;
        }
    }
    emit(&mut out, &json!({"completed":count}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_and_out_of_sequence_replies() {
        let case = needle(1024, 0, 42);
        for raw in [
            String::new(),
            "{}".into(),
            json!({"case_id":"other","text":"x","prompt_tokens":1024,"finish":"stop"}).to_string()
                + "\n",
        ] {
            assert!(exchange(&mut raw.as_bytes(), &mut Vec::new(), "needle", 0, &case).is_err());
        }
    }
}
