use std::path::Path;

use lattice_harness_api::HarnessResult;

use super::manifest::{
    sha256_hex, storage_error, ManifestFile, ModelKind, ModelManifest, Pooling, MANIFEST_FILE,
    MODEL_FILE, TOKENIZER_FILE,
};

const FLOAT: u64 = 1;
const INT64: u64 = 7;
const ATTRIBUTE_INT: u64 = 2;
const OPSET: u64 = 13;
const IR_VERSION: u64 = 8;

fn varint(buffer: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            buffer.push(byte);
            return;
        }
        buffer.push(byte | 0x80);
    }
}

fn key(buffer: &mut Vec<u8>, field: u64, wire: u64) {
    varint(buffer, (field << 3) | wire);
}

fn int_field(buffer: &mut Vec<u8>, field: u64, value: u64) {
    key(buffer, field, 0);
    varint(buffer, value);
}

fn bytes_field(buffer: &mut Vec<u8>, field: u64, value: &[u8]) {
    key(buffer, field, 2);
    varint(buffer, value.len() as u64);
    buffer.extend_from_slice(value);
}

fn message(build: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut buffer = Vec::new();
    build(&mut buffer);
    buffer
}

fn tensor(name: &str, dims: &[u64], data_type: u64, raw: &[u8]) -> Vec<u8> {
    message(|buffer| {
        for dim in dims {
            int_field(buffer, 1, *dim);
        }
        int_field(buffer, 2, data_type);
        bytes_field(buffer, 8, name.as_bytes());
        bytes_field(buffer, 9, raw);
    })
}

fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn int64s(values: &[i64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

enum Dim {
    Param(&'static str),
    Value(u64),
}

fn value_info(name: &str, elem_type: u64, dims: &[Dim]) -> Vec<u8> {
    let shape = message(|buffer| {
        for dim in dims {
            let encoded = message(|inner| match dim {
                Dim::Param(param) => bytes_field(inner, 2, param.as_bytes()),
                Dim::Value(value) => int_field(inner, 1, *value),
            });
            bytes_field(buffer, 1, &encoded);
        }
    });
    let tensor_type = message(|buffer| {
        int_field(buffer, 1, elem_type);
        bytes_field(buffer, 2, &shape);
    });
    let type_proto = message(|buffer| bytes_field(buffer, 1, &tensor_type));
    message(|buffer| {
        bytes_field(buffer, 1, name.as_bytes());
        bytes_field(buffer, 2, &type_proto);
    })
}

fn int_attribute(name: &str, value: u64) -> Vec<u8> {
    message(|buffer| {
        bytes_field(buffer, 1, name.as_bytes());
        int_field(buffer, 3, value);
        int_field(buffer, 20, ATTRIBUTE_INT);
    })
}

fn node(op_type: &str, inputs: &[&str], outputs: &[&str], attributes: &[Vec<u8>]) -> Vec<u8> {
    message(|buffer| {
        for input in inputs {
            bytes_field(buffer, 1, input.as_bytes());
        }
        for output in outputs {
            bytes_field(buffer, 2, output.as_bytes());
        }
        bytes_field(
            buffer,
            3,
            format!("{op_type}_{}", outputs.join("_")).as_bytes(),
        );
        bytes_field(buffer, 4, op_type.as_bytes());
        for attribute in attributes {
            bytes_field(buffer, 5, attribute);
        }
    })
}

fn model(nodes: &[Vec<u8>], initializers: &[Vec<u8>], output: Vec<u8>) -> Vec<u8> {
    let token_dims = [Dim::Param("batch"), Dim::Param("seq")];
    let graph = message(|buffer| {
        for node in nodes {
            bytes_field(buffer, 1, node);
        }
        bytes_field(buffer, 2, b"lattice_fixture");
        for initializer in initializers {
            bytes_field(buffer, 5, initializer);
        }
        bytes_field(buffer, 11, &value_info("input_ids", INT64, &token_dims));
        bytes_field(
            buffer,
            11,
            &value_info("attention_mask", INT64, &token_dims),
        );
        bytes_field(buffer, 12, &output);
    });
    let opset = message(|buffer| int_field(buffer, 2, OPSET));
    message(|buffer| {
        int_field(buffer, 1, IR_VERSION);
        bytes_field(buffer, 2, b"lattice-rag-fixture");
        bytes_field(buffer, 7, &graph);
        bytes_field(buffer, 8, &opset);
    })
}

fn masked_gather(table: &str) -> Vec<Vec<u8>> {
    vec![
        node("Gather", &[table, "input_ids"], &["gathered"], &[]),
        node(
            "Cast",
            &["attention_mask"],
            &["mask_f"],
            &[int_attribute("to", FLOAT)],
        ),
        node("Unsqueeze", &["mask_f", "axis_two"], &["mask_3d"], &[]),
    ]
}

pub fn embedding_model(table: &[f32], vocab: usize, dimensions: usize) -> Vec<u8> {
    let mut nodes = masked_gather("table");
    nodes.push(node(
        "Mul",
        &["gathered", "mask_3d"],
        &["last_hidden_state"],
        &[],
    ));
    let initializers = [
        tensor(
            "table",
            &[vocab as u64, dimensions as u64],
            FLOAT,
            &floats(table),
        ),
        tensor("axis_two", &[1], INT64, &int64s(&[2])),
    ];
    model(
        &nodes,
        &initializers,
        value_info(
            "last_hidden_state",
            FLOAT,
            &[
                Dim::Param("batch"),
                Dim::Param("seq"),
                Dim::Value(dimensions as u64),
            ],
        ),
    )
}

pub fn reranker_model(weights: &[f32]) -> Vec<u8> {
    let mut nodes = masked_gather("weights");
    nodes.push(node("Mul", &["gathered", "mask_3d"], &["weighted"], &[]));
    nodes.push(node(
        "ReduceSum",
        &["weighted", "axis_one"],
        &["logits"],
        &[int_attribute("keepdims", 0)],
    ));
    let initializers = [
        tensor(
            "weights",
            &[weights.len() as u64, 1],
            FLOAT,
            &floats(weights),
        ),
        tensor("axis_two", &[1], INT64, &int64s(&[2])),
        tensor("axis_one", &[1], INT64, &int64s(&[1])),
    ];
    model(
        &nodes,
        &initializers,
        value_info("logits", FLOAT, &[Dim::Param("batch"), Dim::Value(1)]),
    )
}

pub fn word_level_tokenizer(words: &[&str]) -> String {
    let mut vocab = serde_json::Map::new();
    vocab.insert("[PAD]".into(), 0.into());
    vocab.insert("[UNK]".into(), 1.into());
    for word in words {
        let next = vocab.len();
        vocab.entry(word.to_string()).or_insert_with(|| next.into());
    }
    serde_json::json!({
        "version": "1.0",
        "truncation": null,
        "padding": null,
        "added_tokens": [],
        "normalizer": null,
        "pre_tokenizer": {"type": "Whitespace"},
        "post_processor": null,
        "decoder": null,
        "model": {"type": "WordLevel", "vocab": vocab, "unk_token": "[UNK]"}
    })
    .to_string()
}

pub struct FixtureModel<'a> {
    pub name: &'a str,
    pub kind: ModelKind,
    pub dimensions: usize,
    pub query_prefix: &'a str,
    pub document_prefix: &'a str,
    pub model: &'a [u8],
    pub tokenizer: &'a str,
}

impl FixtureModel<'_> {
    pub fn manifest(&self) -> ModelManifest {
        ModelManifest {
            name: self.name.to_string(),
            kind: self.kind,
            dimensions: self.dimensions,
            max_length: 64,
            pooling: Pooling::Mean,
            query_prefix: self.query_prefix.to_string(),
            document_prefix: self.document_prefix.to_string(),
            output: None,
            files: vec![
                ManifestFile {
                    path: MODEL_FILE.into(),
                    sha256: sha256_hex(self.model),
                },
                ManifestFile {
                    path: TOKENIZER_FILE.into(),
                    sha256: sha256_hex(self.tokenizer.as_bytes()),
                },
            ],
        }
    }

    pub fn write(&self, dir: &Path) -> HarnessResult<ModelManifest> {
        let manifest = self.manifest();
        std::fs::create_dir_all(dir).map_err(|error| storage_error("fixture dir", error))?;
        std::fs::write(dir.join(MODEL_FILE), self.model)
            .map_err(|error| storage_error(MODEL_FILE, error))?;
        std::fs::write(dir.join(TOKENIZER_FILE), self.tokenizer)
            .map_err(|error| storage_error(TOKENIZER_FILE, error))?;
        let text = serde_json::to_string_pretty(&manifest)
            .map_err(|error| storage_error(MANIFEST_FILE, error))?;
        std::fs::write(dir.join(MANIFEST_FILE), text)
            .map_err(|error| storage_error(MANIFEST_FILE, error))?;
        Ok(manifest)
    }
}
