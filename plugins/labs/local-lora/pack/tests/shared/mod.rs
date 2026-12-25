//! Lessons for the tiny model of the crate `small-model`, and questions about them.

use std::error::Error;

use lattice_pack_sdk::{Confidentiality, Integrity, TrustLabel};
use serde_json::json;
use small_model::math::Dice;
use training_dataset::{build, sha256, Approval, Basis, Origin, Plan, Record, Rights, Source};

pub type Checked<T = ()> = Result<T, Box<dyn Error>>;

const LETTERS: &[u8; 16] = b"abcdefghijklmnop";

fn word(dice: &mut Dice) -> String {
    let long = 3 + dice.below(3);
    (0..long)
        .map(|_| char::from(LETTERS[dice.below(16)]))
        .collect()
}

pub fn source(id: &str, text: String, confidentiality: Confidentiality, holder: &str) -> Source {
    let sum = sha256(text.as_bytes());
    Source {
        origin: Origin {
            id: id.into(),
            kind: "Document".into(),
            title: id.into(),
            sha256: sum.clone(),
            label: Some(TrustLabel {
                integrity: Integrity::WorkspaceRecord,
                confidentiality,
                origins: vec![id.into()],
            }),
            rights: Some(Rights {
                basis: Basis::OwnWork,
                holder: holder.into(),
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

/// A rule that the model doesn't know, told by examples: a tag is the word after a sign.
pub fn lessons(count: usize, canaries: usize) -> Checked<(Record, String)> {
    let mut dice = Dice(77);
    let mut tags = || -> String {
        let all: Vec<String> = (0..count)
            .map(|_| {
                let word = word(&mut dice);
                if dice.below(2) == 0 {
                    format!("tag {word}>#{word}")
                } else {
                    format!("copy {word}>{word}")
                }
            })
            .collect();
        all.join("\n\n")
    };
    let sources = [
        source("open", tags(), Confidentiality::Workspace, "me"),
        source("own", tags(), Confidentiality::LocalOnly, "my office"),
    ];
    let plan = Plan {
        name: "tags",
        created_at_ms: 9,
        previous: None,
        seed: b"seed",
        canaries,
        longest: 16,
    };
    build(&plan, &sources).map_err(|refusal| refusal.to_string().into())
}

/// Questions as a file. `kind` is a task, and `sign` stands before the answers. None is in
/// `samples`.
pub fn questions(kind: &str, sign: &str, count: usize, samples: &str) -> String {
    let mut dice = Dice(5);
    let mut all = String::new();
    while all.lines().count() < count {
        let word = word(&mut dice);
        let (prompt, answer) = (format!("{kind} {word}>"), format!("{sign}{word}"));
        if !samples.contains(&format!("{prompt}{answer}")) {
            all.push_str(&json!({"prompt": prompt, "answer": answer}).to_string());
            all.push('\n');
        }
    }
    all
}
