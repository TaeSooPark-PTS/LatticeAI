use lattice_core::read::NodeRow;
use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
use lattice_harness_api::model::{ChatMessage, Role};
use lattice_retrieval_engine::bm25::Bm25SidecarIndex;
use lattice_retrieval_engine::native_hnsw::NativeHnswGraph;

pub const CORPUS_NODES: usize = 2_000;
pub const VECTOR_COUNT: usize = 5_000;
pub const VECTOR_DIM: usize = 64;
pub const MARKDOWN_BYTES: usize = 1 << 20;
pub const ACTION_SAMPLES: usize = 100;
pub const SSE_EVENTS: usize = 2_000;
pub const BM25_QUERY: &str = "local graph memory 검색 agent review";

const WORDS: [&str; 32] = [
    "graph",
    "memory",
    "vector",
    "retrieval",
    "agent",
    "workspace",
    "local",
    "model",
    "token",
    "sandbox",
    "ledger",
    "index",
    "query",
    "chunk",
    "prompt",
    "cache",
    "지식",
    "그래프",
    "기억",
    "검색",
    "문서",
    "모델",
    "작업",
    "요약",
    "engine",
    "kernel",
    "harness",
    "policy",
    "review",
    "proposal",
    "snapshot",
    "stream",
];

pub struct Lcg(u64);

impl Lcg {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    pub fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from(self.0 >> 32).unwrap_or(u32::MAX)
    }

    pub fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next_u32()).unwrap_or(0) % bound.max(1)
    }

    pub fn unit(&mut self) -> f32 {
        let value = self.next_u32() >> 8;
        f32::from(u16::try_from(value >> 8).unwrap_or(u16::MAX)) / f32::from(u16::MAX) * 2.0 - 1.0
    }
}

pub fn sentence(rng: &mut Lcg, words: usize) -> String {
    let mut out = String::new();
    for index in 0..words {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(WORDS[rng.below(WORDS.len())]);
    }
    out
}

pub fn bm25_corpus() -> Vec<NodeRow> {
    let mut rng = Lcg::new(1);
    (0..CORPUS_NODES)
        .map(|index| NodeRow {
            id: format!("node-{index:05}"),
            node_type: Some(
                if index % 3 == 0 {
                    "Document"
                } else {
                    "Concept"
                }
                .to_string(),
            ),
            title: Some(sentence(&mut rng, 4)),
            summary: Some(sentence(&mut rng, 60)),
            metadata_json: Some(format!(
                "{{\"tags\":[\"{}\",\"{}\"]}}",
                WORDS[index % WORDS.len()],
                WORDS[(index * 7) % WORDS.len()]
            )),
            updated_at: Some("2026-12-04T00:00:00Z".to_string()),
        })
        .collect()
}

pub fn bm25_index() -> &'static Bm25SidecarIndex {
    Box::leak(Box::new(Bm25SidecarIndex::from_corpus(&bm25_corpus())))
}

pub fn vector(rng: &mut Lcg) -> Vec<f32> {
    (0..VECTOR_DIM).map(|_| rng.unit()).collect()
}

pub fn hnsw_graph() -> &'static NativeHnswGraph {
    let mut rng = Lcg::new(2);
    let mut graph = NativeHnswGraph::new(VECTOR_DIM);
    for index in 0..VECTOR_COUNT {
        graph.upsert(format!("v{index}"), format!("h{index}"), &vector(&mut rng));
    }
    Box::leak(Box::new(graph))
}

pub fn query_vector() -> Vec<f64> {
    let mut rng = Lcg::new(3);
    vector(&mut rng).into_iter().map(f64::from).collect()
}

pub fn markdown_document() -> &'static str {
    let mut rng = Lcg::new(4);
    let mut out = String::with_capacity(MARKDOWN_BYTES + 4096);
    let mut section = 0usize;
    while out.len() < MARKDOWN_BYTES {
        section += 1;
        out.push_str(&format!(
            "# Section {section} {}\n\n",
            sentence(&mut rng, 3)
        ));
        for sub in 0..3 {
            out.push_str(&format!(
                "## Part {section}.{sub} {}\n\n",
                sentence(&mut rng, 2)
            ));
            for _ in 0..3 {
                out.push_str(&sentence(&mut rng, 80));
                out.push_str(".\n\n");
            }
            for item in 0..4 {
                out.push_str(&format!("- item {item}: {}\n", sentence(&mut rng, 8)));
            }
            out.push_str(
                "\n```rust\nfn step(value: u32) -> u32 {\n    value.wrapping_mul(31)\n}\n```\n\n",
            );
            out.push_str("| key | value |\n| --- | --- |\n");
            for row in 0..3 {
                out.push_str(&format!("| k{row} | {} |\n", sentence(&mut rng, 3)));
            }
            out.push('\n');
        }
    }
    Box::leak(out.into_boxed_str())
}

pub fn action_samples() -> &'static [String] {
    let mut rng = Lcg::new(5);
    let samples: Vec<String> = (0..ACTION_SAMPLES)
        .map(|index| {
            let path = format!("notes/{}.md", WORDS[rng.below(16)]);
            let body = sentence(&mut rng, 12);
            match index % 6 {
                0 => format!(
                    "{{\"tool\": \"write_file\", \"args\": {{\"path\": \"{path}\", \"content\": \"{body}\"}}}}"
                ),
                1 => format!(
                    "Here is the next step.\n```json\n{{\"tool\": \"read_file\", \"args\": {{\"path\": \"{path}\"}}}}\n```"
                ),
                2 => format!(
                    "<think>{body}</think>{{\"tool\": \"search\", \"args\": {{\"query\": \"{body}\"}}}}"
                ),
                3 => format!(
                    "{{\"tool\": \"list_files\", \"args\": {{\"path\": \"{path}\",}},}}"
                ),
                4 => format!(
                    "{{'tool': 'final_answer', 'args': {{'text': '{body}', 'done': True, 'extra': None}}}}"
                ),
                _ => format!(
                    "I will now call a tool: {{\"tool\": \"write_file\", \"args\": {{\"path\": \"{path}\", \"content\": \"{body}\"}}}} and then stop."
                ),
            }
        })
        .collect();
    Box::leak(samples.into_boxed_slice())
}

pub fn sse_stream() -> &'static str {
    let mut rng = Lcg::new(6);
    let mut out = String::new();
    for index in 0..SSE_EVENTS {
        let piece = WORDS[rng.below(WORDS.len())];
        out.push_str(&format!(
            "data: {{\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{piece} \"}},\"finish_reason\":null}}],\"n\":{index}}}\n\n"
        ));
    }
    out.push_str("data: [DONE]\n\n");
    Box::leak(out.into_boxed_str())
}

pub fn prompt_segments() -> Vec<PromptSegment> {
    let mut rng = Lcg::new(7);
    let mut segments = Vec::new();
    let plan = [
        (
            ContextCategory::SystemPolicy,
            Stability::Static,
            Role::System,
            1,
        ),
        (
            ContextCategory::ToolSchemas,
            Stability::Static,
            Role::System,
            1,
        ),
        (
            ContextCategory::ProceduralMemory,
            Stability::SessionStable,
            Role::System,
            1,
        ),
        (
            ContextCategory::RepoMap,
            Stability::SessionStable,
            Role::System,
            1,
        ),
        (ContextCategory::History, Stability::History, Role::User, 4),
        (
            ContextCategory::History,
            Stability::History,
            Role::Assistant,
            4,
        ),
        (ContextCategory::Retrieval, Stability::Turn, Role::User, 2),
        (
            ContextCategory::UserTurn,
            Stability::TurnVolatile,
            Role::User,
            1,
        ),
    ];
    for (category, stability, role, count) in plan {
        for _ in 0..count {
            segments.push(PromptSegment {
                category,
                stability,
                message: ChatMessage::text(role, sentence(&mut rng, 120)),
            });
        }
    }
    segments
}

#[cfg(test)]
mod tests;
