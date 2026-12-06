use serde_json::{json, Value};

pub const CHAT_SYSTEM: &str = "You are Lattice, a careful local assistant. Answer briefly and precisely. When the user writes in Korean, answer in Korean.";

pub const CHAT_TURNS: [&str; 10] = [
    "Give me a one-sentence definition of a knowledge graph.",
    "지식 그래프에서 엔티티와 관계의 차이를 한 문장으로 설명해 줘.",
    "Name two common ways to store a graph on disk.",
    "그중 하나를 SQLite로 구현한다면 테이블을 어떻게 나눌까?",
    "What index would make neighbour lookups fast in that schema?",
    "이중 시간축(bi-temporal)이 무엇인지 짧게 알려 줘.",
    "How would you query the state of an entity as of last Tuesday?",
    "증분 동기화에서 변경된 청크만 다시 색인하려면 무엇을 저장해야 해?",
    "Summarise our conversation so far in three bullet points.",
    "마지막으로, 오늘 대화의 핵심을 한 줄로 정리해 줘.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayCase {
    Clean,
    Retry,
}

impl ReplayCase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Clean => "clean_done_trusted",
            Self::Retry => "verify_retry_then_failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadKind {
    MultiTurnChat,
    ChatLayout { turn: bool },
    KvRestore,
    Needle { tokens: u32 },
    GroundedAnswers,
    Replay { case: ReplayCase, stable: bool },
    Prefill { tokens: u32 },
    CodeEdit,
}

impl WorkloadKind {
    pub fn parse(name: &str, prefill_tokens: u32) -> Result<Self, String> {
        match name.trim() {
            "w1" | "chat" | "multi-turn-chat" => Ok(Self::MultiTurnChat),
            "chat-legacy" => Ok(Self::ChatLayout { turn: false }),
            "chat-turn" => Ok(Self::ChatLayout { turn: true }),
            "d1-legacy" => Ok(Self::Replay {
                case: ReplayCase::Clean,
                stable: false,
            }),
            "d1-stable" => Ok(Self::Replay {
                case: ReplayCase::Clean,
                stable: true,
            }),
            "d1-retry-legacy" => Ok(Self::Replay {
                case: ReplayCase::Retry,
                stable: false,
            }),
            "d1-retry-stable" => Ok(Self::Replay {
                case: ReplayCase::Retry,
                stable: true,
            }),
            "needle-16k" => Ok(Self::Needle { tokens: 16_384 }),
            "needle-32k" => Ok(Self::Needle { tokens: 32_768 }),
            "rag-answers" => Ok(Self::GroundedAnswers),
            "kv-restore" => Ok(Self::KvRestore),
            "spec-code" | "code-edit" => Ok(Self::CodeEdit),
            "prefill" => Ok(Self::Prefill {
                tokens: prefill_tokens,
            }),
            other => Err(format!(
                "unknown workload '{other}' (see perf_bench help for supported workloads)"
            )),
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::Needle { tokens } => format!("needle-{tokens}"),
            Self::GroundedAnswers => "rag-answers".into(),
            Self::KvRestore => "kv-restore".into(),
            Self::Replay { case, stable } => {
                let prefix = match case {
                    ReplayCase::Clean => "d1",
                    ReplayCase::Retry => "d1-retry",
                };
                let layout = if stable { "stable" } else { "legacy" };
                format!("{prefix}-{layout}")
            }
            Self::MultiTurnChat => "w1-multi-turn-chat".to_string(),
            Self::ChatLayout { turn } => if turn { "chat-turn" } else { "chat-legacy" }.into(),
            Self::Prefill { tokens } => format!("prefill-{tokens}"),
            Self::CodeEdit => "spec-code".into(),
        }
    }

    pub fn description(self) -> String {
        match self {
            Self::Needle { .. } => "W4 archive code at rotating 10%, 50%, and 90% depths; measured input within 5% of target".into(),
            Self::GroundedAnswers => "W2 first fixture per RAG category, top eight scoped records, strict JSON claim and source checks".into(),
            Self::KvRestore => "Fresh versus restored next token on a dedicated local slot".into(),
            Self::Replay {case, ..} => format!("Recorded {} executor calls, without tool execution", case.key()),
            Self::MultiTurnChat => "W1: 10-turn Korean/English chat; the full history is resent each turn so the engine can reuse the KV prefix".to_string(),
            Self::ChatLayout { turn: false } => "Product chat layout before 6.6: recent conversation and retrieved sources inside the system prompt".into(),
            Self::ChatLayout { turn: true } => "Product chat layout from 6.6: static system prompt, prior turns as messages, retrieved sources in the latest turn".into(),
            Self::CodeEdit => "Three single-turn code edits that must echo a Rust, Python and TypeScript file with one small change; the output overlaps the prompt, as in speculative-decoding friendly work".into(),
            Self::Prefill { tokens } => format!("Single prompt of about {tokens} tokens of deterministic filler; step 0 is a cold prefill and step 1 repeats it to measure exact-prefix reuse"),
        }
    }
}

pub fn filler_text(approx_tokens: u32) -> String {
    const WORDS: [&str; 16] = [
        "lattice", "graph", "memory", "vector", "token", "prefix", "cache", "engine", "planner",
        "budget", "context", "window", "expert", "layer", "stream", "ledger",
    ];
    let mut out = String::with_capacity(approx_tokens as usize * 8);
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    for index in 0..approx_tokens {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if index > 0 {
            out.push(if index % 24 == 0 { '\n' } else { ' ' });
        }
        out.push_str(WORDS[(state % WORDS.len() as u64) as usize]);
    }
    out
}

pub fn prefill_messages(tokens: u32) -> Vec<Value> {
    vec![
        json!({"role": "system", "content": CHAT_SYSTEM}),
        json!({"role": "user", "content": format!("Read the notes below, then reply with the single word OK.\n\n{}", filler_text(tokens))}),
    ]
}
