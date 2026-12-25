//! Teaches an adapter to a real model and tries it:
//! `trial <model folder> <texts> <own questions> <general questions> <settings as JSON>`.
//! Texts are apart by an empty line. It works in the current folder.

use std::error::Error;
use std::io::Write;
use std::path::Path;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Confidentiality, Content, Integrity, TrustLabel};
use local_lora_pack::LocalLora;
use serde_json::{json, Value};
use training_dataset::{build, sha256, Approval, Basis, Origin, Plan, Rights, Source};

fn source(text: String) -> Source {
    let sum = sha256(text.as_bytes());
    Source {
        origin: Origin {
            id: "texts".into(),
            kind: "Document".into(),
            title: "texts".into(),
            sha256: sum.clone(),
            label: Some(TrustLabel {
                integrity: Integrity::WorkspaceRecord,
                confidentiality: Confidentiality::Workspace,
                origins: vec!["texts".into()],
            }),
            rights: Some(Rights {
                basis: Basis::OwnWork,
                holder: "trial".into(),
                reference: None,
            }),
            approval: Some(Approval {
                at_ms: 5,
                sha256: sum,
            }),
            derived_from: Vec::new(),
        },
        text,
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let [model, texts, own, general, settings] = &given[..] else {
        return Err("name a model, texts, two files of questions and the settings".into());
    };
    let plan = Plan {
        name: "trial",
        created_at_ms: 9,
        previous: None,
        seed: b"seed",
        canaries: 4,
        longest: 512,
    };
    let (record, samples) = build(&plan, &[source(std::fs::read_to_string(texts)?)])
        .map_err(|refusal| refusal.to_string())?;
    let lines = "application/jsonl";
    let mut host = MemoryHost::for_pack::<LocalLora>()?;
    for name in ["config.json", "tokenizer.json", "model.safetensors"] {
        let bytes = std::fs::read(Path::new(model).join(name))?;
        host = host.file("model", name, "application/octet-stream", &bytes);
    }
    host = host
        .file(
            "record",
            "record.json",
            "application/json",
            &serde_json::to_vec(&record)?,
        )
        .file("samples", "samples.jsonl", lines, samples.as_bytes());
    let taught = host.run::<LocalLora>("teach", serde_json::from_str::<Value>(settings)?)?;
    let first = taught.files.first().ok_or("no adapter")?;
    let adapter = match &first.content {
        Content::Inline(bytes) => bytes.0.clone(),
        Content::File(own) => std::fs::read(own)?,
    };
    let mut out = std::io::stdout();
    writeln!(
        out,
        "{} {}",
        taught.output["loss"], taught.output["seconds"]
    )?;
    let host = host
        .file(
            "adapter",
            "adapter.safetensors",
            "application/octet-stream",
            &adapter,
        )
        .file("questions", "own.jsonl", lines, &std::fs::read(own)?)
        .file("general", "general.jsonl", lines, &std::fs::read(general)?);
    let judged = host.run::<LocalLora>("judge", json!({}))?.output;
    writeln!(out, "{}", judged["adapter"]["trial"])?;
    Ok(())
}
