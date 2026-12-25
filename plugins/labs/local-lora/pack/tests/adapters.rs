//! Teaches adapters to the tiny model of the crate `small-model` and tries them.

mod shared;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, PackResult};
use local_lora_pack::LocalLora;
use serde_json::{json, Value};
use shared::{lessons, questions, Checked};
use training_dataset::{sha256, Record};

const CONFIG: &[u8] = include_bytes!("../../../small-model/tests/toy/config.json");
const WEIGHTS: &[u8] = include_bytes!("../../../small-model/tests/toy/model.safetensors");
fn host() -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<LocalLora>()?
        .file("model", "config.json", "application/json", CONFIG)
        .file(
            "model",
            "model.safetensors",
            "application/octet-stream",
            WEIGHTS,
        ))
}

fn with(host: MemoryHost, record: &Record, samples: &str) -> Checked<MemoryHost> {
    let record = serde_json::to_vec(record)?;
    Ok(host
        .file("record", "record.json", "application/json", &record)
        .file(
            "samples",
            "samples.jsonl",
            "application/jsonl",
            samples.as_bytes(),
        ))
}

struct Taught {
    host: MemoryHost,
    output: Value,
    file: Vec<u8>,
}

fn teach(host: MemoryHost, input: Value) -> Checked<Taught> {
    let outcome = host.run::<LocalLora>("teach", input)?;
    let first = outcome.files.first().ok_or("no adapter")?;
    let Content::Inline(Bytes(file)) = first.content.clone() else {
        return Err("the adapter is not inline".into());
    };
    Ok(Taught {
        host,
        output: outcome.output,
        file,
    })
}

const FILE: (&str, &str) = ("adapter.safetensors", "application/octet-stream");

fn judged(taught: Taught, own: &str, general: &str) -> PackResult<(MemoryHost, Value, Vec<u8>)> {
    let lines = "application/jsonl";
    let host = taught
        .host
        .file("adapter", FILE.0, FILE.1, &taught.file)
        .file("questions", "own.jsonl", lines, own.as_bytes())
        .file("general", "general.jsonl", lines, general.as_bytes());
    let output = host.run::<LocalLora>("judge", json!({}))?.output;
    Ok((host, output, taught.file))
}

/// Asks with an adapter on a computer that remembers what `before` remembers of it.
fn ask(before: &MemoryHost, file: &[u8], prompt: &str) -> PackResult<Value> {
    let key = format!("adapter/{}", sha256(file));
    let mut host = host()?.file("adapter", FILE.0, FILE.1, file);
    if let Some(entry) = before.stored(&key) {
        host = host.record(&key, &entry);
    }
    let input = json!({"prompt": prompt, "most": 5});
    Ok(host.run::<LocalLora>("ask", input)?.output)
}

fn code<T>(result: PackResult<T>) -> String {
    match result {
        Ok(_) => "none".into(),
        Err(error) => format!("{:?}: {}", error.code, error.message),
    }
}

fn general() -> String {
    questions("copy", "", 60, "")
}

#[test]
fn an_adapter_learns_a_rule_keeps_the_strictest_label_and_answers_after_its_trial() -> Checked {
    let (record, samples) = lessons(1500, 4)?;
    let input = json!({"name": "tags", "steps": 600, "rate": 0.005, "rank": 16, "batch": 32});
    let taught = teach(with(host()?, &record, &samples)?, input)?;
    let adapter = &taught.output["adapter"];
    let label = json!({
        "integrity": "workspace_record",
        "confidentiality": "local_only",
        "origins": ["open", "own"]
    });
    assert_eq!(adapter["label"], label);
    assert_eq!(adapter["rights"].as_array().map(Vec::len), Some(2));
    assert_eq!(adapter["state"], "untried");
    let refused = code(ask(&taught.host, &taught.file, "tag bako>"));
    assert!(refused.contains("not passed its trial"), "{refused}");

    let (host, output, file) = judged(taught, &questions("tag", "#", 40, &samples), &general())?;
    let trial = &output["adapter"]["trial"];
    eprintln!("{trial}");
    assert_eq!(output["adapter"]["state"], "passed", "{trial}");
    let said = ask(&host, &file, "tag bako>")?;
    assert_eq!(said["answer"], "#bako");
    assert_eq!(said["label"], label);
    Ok(())
}

#[test]
fn dora_on_a_model_in_four_bits_learns_too_and_can_go_on_later() -> Checked {
    let (record, samples) = lessons(400, 4)?;
    let input = json!({
        "name": "tags", "method": "dora", "four_bits": true, "steps": 100, "rate": 0.005, "batch": 16
    });
    let first = teach(with(host()?, &record, &samples)?, input)?;
    let more = first.host.file("adapter", FILE.0, FILE.1, &first.file);
    let input = json!({"name": "tags", "steps": 100, "rate": 0.005, "batch": 16});
    let second = teach(more, input)?;
    let adapter = &second.output["adapter"];
    assert_eq!(adapter["steps"], 200);
    assert_eq!(adapter["four_bits"], true);
    assert_eq!(adapter["worn"]["use_dora"], true);
    let (from, to) = (
        &first.output["loss"]["before"],
        &second.output["loss"]["after"],
    );
    assert!(
        to.as_f64() < from.as_f64().map(|loss| loss * 0.6),
        "{from} {to}"
    );
    let all = second.host.run::<LocalLora>("adapters", json!({}));
    assert!(code(all).starts_with("InvalidInput"));
    Ok(())
}

#[test]
fn an_adapter_that_gives_a_marker_away_is_stopped() -> Checked {
    let (record, samples) = lessons(3, 2)?;
    let input = json!({"name": "tags", "rank": 16, "steps": 260, "rate": 0.01, "batch": 8});
    let taught = teach(with(host()?, &record, &samples)?, input)?;
    let (host, output, file) = judged(taught, &questions("tag", "#", 20, &samples), &general())?;
    let trial = &output["adapter"]["trial"];
    eprintln!("{trial}");
    assert_eq!(output["adapter"]["state"], "stopped");
    assert_eq!(trial["found"], json!(["canary-1-0", "canary-1-1"]));
    let refused = code(ask(&host, &file, "tag bako>"));
    assert!(refused.starts_with("Denied"), "{refused}");
    Ok(())
}

#[test]
fn nothing_is_learned_from_the_battery_or_from_samples_that_changed() -> Checked {
    let (record, samples) = lessons(20, 1)?;
    let input = json!({"name": "tags", "steps": 1});
    let host = with(host()?, &record, &samples)?;
    let away = host.power(false, true);
    let refused = code(away.run::<LocalLora>("teach", input.clone()));
    assert!(refused.starts_with("Unavailable"), "{refused}");
    let busy = away.power(true, false);
    busy.cancel();
    assert!(code(busy.run::<LocalLora>("teach", input.clone())).starts_with("Cancelled"));
    assert_eq!(busy.reported_progress(), []);
    let changed = with(self::host()?, &record, &samples.replacen("tag", "bag", 1))?;
    let refused = code(changed.run::<LocalLora>("teach", input));
    assert!(refused.starts_with("Denied"), "{refused}");
    Ok(())
}

#[test]
fn a_trial_needs_enough_new_questions_and_the_same_files() -> Checked {
    let (record, samples) = lessons(20, 1)?;
    let input = json!({"name": "tags", "steps": 1});
    let again = || -> Checked<Taught> { teach(with(host()?, &record, &samples)?, input.clone()) };
    let few = questions("tag", "#", 19, &samples);
    let refused = code(judged(again()?, &few, &general()));
    assert!(refused.contains("at least 20"), "{refused}");
    let seen: Vec<Value> = samples
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let seen = seen
        .iter()
        .find_map(|sample| sample["text"].as_str()?.split_once('>'));
    let (prompt, answer) = seen.ok_or("no sample")?;
    let known = json!({"prompt": format!("{prompt}>"), "answer": answer});
    let refused = code(judged(again()?, &format!("{few}{known}\n"), &general()));
    assert!(
        refused.contains("question 20 is in the samples"),
        "{refused}"
    );
    let mut other = again()?;
    if let Some(last) = other.file.last_mut() {
        *last ^= 1;
    }
    let refused = code(judged(
        other,
        &questions("tag", "#", 20, &samples),
        &general(),
    ));
    assert!(refused.starts_with("Denied"), "{refused}");
    Ok(())
}
