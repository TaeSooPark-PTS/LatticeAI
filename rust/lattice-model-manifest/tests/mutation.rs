use std::io::Cursor;

use lattice_model_manifest::{gguf, safetensors, KvDtype, ModelManifest, SwaCells};

const MUTATIONS_PER_SEED: u32 = 6_000;
const INTERESTING_U64: [u64; 9] = [
    0,
    1,
    0x7f,
    0xffff_ffff,
    0x1_0000_0000,
    16 * 1024 * 1024 + 1,
    1 << 40,
    i64::MAX as u64,
    u64::MAX,
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap_or(1)).unwrap_or(0)
    }
}

fn push_str(buf: &mut Vec<u8>, text: &str) {
    buf.extend_from_slice(&(text.len() as u64).to_le_bytes());
    buf.extend_from_slice(text.as_bytes());
}

fn push_kv_u32(buf: &mut Vec<u8>, key: &str, value: u32) {
    push_str(buf, key);
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&value.to_le_bytes());
}

fn push_kv_str(buf: &mut Vec<u8>, key: &str, value: &str) {
    push_str(buf, key);
    buf.extend_from_slice(&8u32.to_le_bytes());
    push_str(buf, value);
}

fn push_kv_u32_array(buf: &mut Vec<u8>, key: &str, values: &[u32]) {
    push_str(buf, key);
    buf.extend_from_slice(&9u32.to_le_bytes());
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&(values.len() as u64).to_le_bytes());
    for value in values {
        buf.extend_from_slice(&value.to_le_bytes());
    }
}

fn push_kv_str_array(buf: &mut Vec<u8>, key: &str, values: &[&str]) {
    push_str(buf, key);
    buf.extend_from_slice(&9u32.to_le_bytes());
    buf.extend_from_slice(&8u32.to_le_bytes());
    buf.extend_from_slice(&(values.len() as u64).to_le_bytes());
    for value in values {
        push_str(buf, value);
    }
}

fn push_tensor(buf: &mut Vec<u8>, name: &str, dims: &[u64], dtype: u32) {
    push_str(buf, name);
    buf.extend_from_slice(&(dims.len() as u32).to_le_bytes());
    for dim in dims {
        buf.extend_from_slice(&dim.to_le_bytes());
    }
    buf.extend_from_slice(&dtype.to_le_bytes());
    buf.extend_from_slice(&0u64.to_le_bytes());
}

fn gguf_seed() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&4u64.to_le_bytes());
    buf.extend_from_slice(&9u64.to_le_bytes());
    push_kv_str(&mut buf, "general.architecture", "qwen3moe");
    push_kv_u32(&mut buf, "qwen3moe.block_count", 4);
    push_kv_u32(&mut buf, "qwen3moe.context_length", 32_768);
    push_kv_u32(&mut buf, "qwen3moe.embedding_length", 2048);
    push_kv_u32(&mut buf, "qwen3moe.attention.head_count", 16);
    push_kv_u32_array(&mut buf, "qwen3moe.attention.head_count_kv", &[4, 4, 0, 4]);
    push_kv_u32(&mut buf, "qwen3moe.expert_count", 8);
    push_kv_str_array(&mut buf, "tokenizer.ggml.tokens", &["<s>", "</s>", "hi"]);
    push_kv_str(
        &mut buf,
        "tokenizer.chat_template",
        "{% if enable_thinking %}<think>{% endif %}{{ tools }}",
    );
    push_tensor(&mut buf, "blk.0.attn_q.weight", &[2048, 2048], 12);
    push_tensor(&mut buf, "blk.0.ffn_gate_inp.weight", &[2048, 8], 1);
    push_tensor(&mut buf, "blk.0.ffn_up_exps.weight", &[2048, 768, 8], 12);
    push_tensor(&mut buf, "blk.0.nextn.weight", &[2048, 2048], 12);
    buf
}

fn safetensors_seed() -> Vec<u8> {
    let header = br#"{"__metadata__":{"format":"mlx"},"model.layers.0.mlp.experts.0.up_proj.weight":{"dtype":"BF16","shape":[64,32],"data_offsets":[0,4096]},"model.layers.0.mlp.gate.weight":{"dtype":"BF16","shape":[8,32],"data_offsets":[4096,4608]},"lm_head.weight":{"dtype":"BF16","shape":[100,32],"data_offsets":[4608,11008]},"vision_tower.proj":{"dtype":"F32","shape":[4,4],"data_offsets":[11008,11072]}}"#;
    let mut buf = (header.len() as u64).to_le_bytes().to_vec();
    buf.extend_from_slice(header);
    buf
}

fn config_seed() -> Vec<u8> {
    br#"{"model_type":"qwen3_moe","num_hidden_layers":4,"hidden_size":2048,"vocab_size":151936,"max_position_embeddings":32768,"num_attention_heads":16,"num_key_value_heads":4,"head_dim":128,"sliding_window":4096,"layer_types":["sliding_attention","full_attention","linear_attention","mamba"],"num_experts":8,"num_experts_per_tok":2}"#.to_vec()
}

type Runner = fn(&[u8]) -> bool;

fn mutate(seed: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..=rng.below(3) {
        let len = data.len();
        match rng.below(7) {
            0 if len > 0 => {
                let at = rng.below(len);
                data[at] ^= 1 << rng.below(8);
            }
            1 if len > 0 => {
                let at = rng.below(len);
                data[at] = [0x00, 0xff, 0x7f, 0x80, b'"', b'{', b'9'][rng.below(7)];
            }
            2 if len >= 8 => {
                let at = rng.below(len - 7);
                let value = INTERESTING_U64[rng.below(INTERESTING_U64.len())];
                data[at..at + 8].copy_from_slice(&value.to_le_bytes());
            }
            3 if len >= 4 => {
                let at = rng.below(len - 3);
                let value = u32::try_from(rng.below(16)).unwrap_or(0);
                data[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            4 => data.truncate(rng.below(len + 1)),
            5 if len > 0 => {
                let start = rng.below(len);
                let end = (start + 1 + rng.below(32)).min(len);
                let chunk = data[start..end].to_vec();
                let at = rng.below(len + 1);
                data.splice(at..at, chunk);
            }
            _ if len > 0 => {
                let start = rng.below(len);
                let end = (start + 1 + rng.below(16)).min(len);
                data.drain(start..end);
            }
            _ => {}
        }
    }
    data
}

fn exercise(manifest: &ModelManifest) {
    assert!(manifest.arch.layer_count() <= 1024);
    for (k, v) in [
        (KvDtype::F16, KvDtype::F16),
        (KvDtype::Q8_0, KvDtype::Q8_0),
        (KvDtype::Q4_0, KvDtype::Q4_0),
    ] {
        let short = manifest
            .arch
            .kv_bytes(4_096, k, v, SwaCells::Window { ubatch: 512 });
        let long = manifest.arch.kv_bytes(u32::MAX, k, v, SwaCells::Full);
        assert!(short <= long);
    }
    let _ = manifest.arch.recurrent_state_bytes();
    let _ = manifest.bytes.non_expert_bytes();
    assert!(manifest.quant_bits_per_weight.is_finite() || manifest.bytes.total_weight_bytes == 0);
}

fn run_gguf(data: &[u8]) -> bool {
    let fallback = u64::try_from(data.len()).unwrap_or(0);
    gguf::inspect_reader(Cursor::new(data), String::new(), fallback)
        .map(|manifest| exercise(&manifest))
        .is_ok()
}

fn run_safetensors(data: &[u8]) -> bool {
    safetensors::inspect_header_prefix(data)
        .map(|(bytes, _elements)| {
            assert!(bytes.vision_bytes <= bytes.total_weight_bytes);
            assert!(bytes.expert_bytes <= bytes.total_weight_bytes);
        })
        .is_ok()
}

fn run_config(data: &[u8]) -> bool {
    safetensors::inspect_config(data)
        .map(|arch| {
            assert!(arch.layer_count() <= 1024);
            let _ = arch.kv_bytes(u32::MAX, KvDtype::F16, KvDtype::F16, SwaCells::Full);
        })
        .is_ok()
}

#[test]
fn seeds_parse_into_the_expected_shapes() {
    let manifest = gguf::inspect_reader(Cursor::new(gguf_seed()), String::new(), 0).expect("gguf");
    assert_eq!(manifest.arch.layer_count(), 4);
    assert_eq!(manifest.arch.moe.map(|moe| moe.experts), Some(8));
    let (bytes, elements) = safetensors::inspect_header_prefix(&safetensors_seed()).expect("st");
    assert_eq!(bytes.total_weight_bytes, 11_072);
    assert_eq!(bytes.vision_bytes, 64);
    assert!(elements > 0);
    let arch = safetensors::inspect_config(&config_seed()).expect("config");
    assert_eq!(arch.layer_count(), 4);
    assert!(arch.is_hybrid());
}

#[test]
fn every_truncation_of_every_seed_is_rejected_or_parsed_without_panicking() {
    let gguf = gguf_seed();
    for end in 0..gguf.len() {
        assert!(gguf::inspect_reader(Cursor::new(&gguf[..end]), String::new(), 0).is_err());
    }
    let st = safetensors_seed();
    for end in 0..st.len() {
        assert!(safetensors::inspect_header_prefix(&st[..end]).is_err());
    }
    let config = config_seed();
    let parsed = (0..config.len())
        .filter(|end| run_config(&config[..*end]))
        .count();
    assert_eq!(parsed, 0);
}

#[test]
fn deterministic_mutations_never_panic_or_escape_the_header_limits() {
    let mut rng = Rng(0x5eed_1a77_1ce0_2026);
    let seeds: [(Runner, Vec<u8>); 3] = [
        (run_gguf, gguf_seed()),
        (run_safetensors, safetensors_seed()),
        (run_config, config_seed()),
    ];
    for (run, seed) in &seeds {
        let parsed = (0..MUTATIONS_PER_SEED)
            .filter(|_| run(&mutate(seed, &mut rng)))
            .count();
        assert!(parsed > 0, "no mutation of a seed still parsed");
        assert!(
            parsed < MUTATIONS_PER_SEED as usize,
            "every mutation parsed"
        );
    }
}

#[test]
fn hostile_length_fields_are_refused_before_allocation() {
    let mut huge_string = b"GGUF".to_vec();
    huge_string.extend_from_slice(&3u32.to_le_bytes());
    huge_string.extend_from_slice(&0u64.to_le_bytes());
    huge_string.extend_from_slice(&1u64.to_le_bytes());
    huge_string.extend_from_slice(&u64::MAX.to_le_bytes());
    assert!(gguf::inspect_reader(Cursor::new(huge_string), String::new(), 0).is_err());

    let mut huge_header = u64::MAX.to_le_bytes().to_vec();
    huge_header.extend_from_slice(b"{}");
    assert!(safetensors::inspect_header_prefix(&huge_header).is_err());

    for layers in ["0", "1025", "4294967296", "-1", "1e9"] {
        let config = format!(r#"{{"num_hidden_layers":{layers},"num_attention_heads":0}}"#);
        let arch = safetensors::inspect_config(config.as_bytes()).expect("config");
        assert!(!arch.known);
        assert!(arch.layer_count() <= 64);
    }
}

#[test]
#[ignore = "writes the cargo-fuzz seed corpus; run before cargo fuzz"]
fn export_fuzz_seed_corpus() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fuzz/corpus");
    for (target, seed) in [
        ("gguf_header", gguf_seed()),
        ("safetensors_header", safetensors_seed()),
        ("model_config", config_seed()),
    ] {
        let dir = root.join(target);
        std::fs::create_dir_all(&dir).expect("corpus dir");
        std::fs::write(dir.join("seed"), seed).expect("seed");
    }
}
