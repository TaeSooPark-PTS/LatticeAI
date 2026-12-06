#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentProfile {
    pub name: &'static str,
    pub transcript_window: usize,
    pub parse_failure_budget: u32,
    pub escalate_after: u32,
    pub direct_path_fallback: bool,
    pub result_chars: usize,
    pub lean_context: bool,
    pub regeneration_retries: u32,
    pub decomposed: bool,
    pub forced_json_prefix: bool,
    pub micro_turn_cap: u32,
}

pub const STANDARD: AgentProfile = AgentProfile {
    name: "standard",
    transcript_window: 8,
    parse_failure_budget: 3,
    escalate_after: 2,
    direct_path_fallback: false,
    result_chars: 700,
    lean_context: false,
    regeneration_retries: 0,
    decomposed: false,
    forced_json_prefix: false,
    micro_turn_cap: 0,
};

pub const COMPACT: AgentProfile = AgentProfile {
    name: "compact",
    transcript_window: 4,
    parse_failure_budget: 4,
    escalate_after: 1,
    direct_path_fallback: true,
    result_chars: 200,
    lean_context: true,
    regeneration_retries: 1,
    decomposed: false,
    forced_json_prefix: true,
    micro_turn_cap: 0,
};

pub const GUIDED: AgentProfile = AgentProfile {
    name: "guided",
    transcript_window: 2,
    parse_failure_budget: 3,
    escalate_after: 1,
    direct_path_fallback: true,
    result_chars: 160,
    lean_context: true,
    regeneration_retries: 1,
    decomposed: true,
    forced_json_prefix: false,
    micro_turn_cap: 3,
};
