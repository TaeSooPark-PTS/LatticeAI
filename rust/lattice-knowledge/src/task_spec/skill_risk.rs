use serde_json::{json, Value};

/// Highest action tier a skill can reach. A3 and above always need an explicit approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActionTier {
    A0,
    A1,
    A2,
    A3,
    A4,
}

impl ActionTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::A0 => "A0",
            Self::A1 => "A1",
            Self::A2 => "A2",
            Self::A3 => "A3",
            Self::A4 => "A4",
        }
    }
}

/// Capabilities a skill gains from the tools it is allowed to call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillRisk {
    pub tier: ActionTier,
    pub write: bool,
    pub destructive: bool,
    pub shell: bool,
    pub network: bool,
    pub desktop: bool,
    pub outside_workspace: bool,
}

const NONE: SkillRisk = SkillRisk {
    tier: ActionTier::A0,
    write: false,
    destructive: false,
    shell: false,
    network: false,
    desktop: false,
    outside_workspace: false,
};

const UNKNOWN: SkillRisk = SkillRisk {
    tier: ActionTier::A4,
    write: true,
    destructive: true,
    shell: true,
    network: true,
    desktop: true,
    outside_workspace: true,
};

fn tool_risk(tool: &str) -> SkillRisk {
    match tool {
        "final" => NONE,
        "list_dir"
        | "workspace_tree"
        | "read_file"
        | "search_files"
        | "grep"
        | "inspect_html"
        | "preview_url"
        | "todo_read"
        | "knowledge_search"
        | "knowledge_tree"
        | "knowledge_graph_search"
        | "knowledge_graph_graph"
        | "knowledge_graph_context"
        | "obsidian_search"
        | "obsidian_tree" => SkillRisk {
            tier: ActionTier::A1,
            ..NONE
        },
        "local_list" | "local_read" | "read_document" => SkillRisk {
            tier: ActionTier::A2,
            outside_workspace: true,
            ..NONE
        },
        "git_status" | "git_diff" | "git_log" | "git_show" | "code_usages" | "code_impact" => {
            SkillRisk {
                tier: ActionTier::A2,
                shell: true,
                ..NONE
            }
        }
        "web_fetch" | "web_search" => SkillRisk {
            tier: ActionTier::A2,
            network: true,
            outside_workspace: true,
            ..NONE
        },
        "network_status" => SkillRisk {
            tier: ActionTier::A2,
            shell: true,
            network: true,
            outside_workspace: true,
            ..NONE
        },
        "computer_screenshot"
        | "computer_ui_inspect"
        | "computer_status"
        | "chrome_status"
        | "computer_use_status"
        | "vision_analyze" => SkillRisk {
            tier: ActionTier::A2,
            desktop: true,
            outside_workspace: true,
            ..NONE
        },
        "write_file"
        | "edit_file"
        | "todo_write"
        | "create_web_project"
        | "create_docx"
        | "create_xlsx"
        | "create_pptx"
        | "create_pdf"
        | "knowledge_save"
        | "obsidian_save"
        | "knowledge_graph_ingest" => SkillRisk {
            tier: ActionTier::A3,
            write: true,
            ..NONE
        },
        "clear_history" => SkillRisk {
            tier: ActionTier::A3,
            write: true,
            destructive: true,
            ..NONE
        },
        "local_write" => SkillRisk {
            tier: ActionTier::A4,
            write: true,
            outside_workspace: true,
            ..NONE
        },
        "run_command" | "build_project" => SkillRisk {
            tier: ActionTier::A4,
            write: true,
            shell: true,
            ..NONE
        },
        "deploy_project" => SkillRisk {
            tier: ActionTier::A4,
            write: true,
            shell: true,
            network: true,
            ..NONE
        },
        "computer_click" | "computer_type" | "computer_key" | "computer_scroll"
        | "computer_drag" | "computer_move" | "computer_open_app" => SkillRisk {
            tier: ActionTier::A4,
            write: true,
            desktop: true,
            outside_workspace: true,
            ..NONE
        },
        "computer_open_url" => SkillRisk {
            tier: ActionTier::A4,
            write: true,
            network: true,
            desktop: true,
            outside_workspace: true,
            ..NONE
        },
        _ => UNKNOWN,
    }
}

impl SkillRisk {
    /// Combines the capabilities of every allowed tool. An unrecognized tool counts as A4.
    pub fn for_tools<S: AsRef<str>>(tools: &[S]) -> Self {
        tools
            .iter()
            .map(|tool| tool_risk(tool.as_ref().trim()))
            .fold(NONE, |total, tool| Self {
                tier: total.tier.max(tool.tier),
                write: total.write || tool.write,
                destructive: total.destructive || tool.destructive,
                shell: total.shell || tool.shell,
                network: total.network || tool.network,
                desktop: total.desktop || tool.desktop,
                outside_workspace: total.outside_workspace || tool.outside_workspace,
            })
    }

    /// Only skills confined to reading the workspace run without an approval.
    pub fn auto_approve(self) -> bool {
        self.tier <= ActionTier::A1
            && !(self.write
                || self.destructive
                || self.shell
                || self.network
                || self.desktop
                || self.outside_workspace)
    }

    fn label(self) -> &'static str {
        match self.tier {
            ActionTier::A4 => "exec",
            ActionTier::A3 => "write",
            _ => "read",
        }
    }

    pub fn to_json(self, allowed_tools: &[String]) -> Value {
        json!({
            "risk": self.label(),
            "max_action_tier": self.tier.as_str(),
            "write": self.write,
            "destructive": self.destructive,
            "shell": self.shell,
            "network": self.network,
            "desktop": self.desktop,
            "auto_approve": self.auto_approve(),
            "sandbox": if self.outside_workspace { "system" } else { "workspace" },
            "rollback": "revision",
            "allowed_tools": allowed_tools,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_workspace_reads_are_auto_approved() {
        assert!(SkillRisk::for_tools::<&str>(&[]).auto_approve());
        assert!(SkillRisk::for_tools(&["knowledge_search", "read_file"]).auto_approve());
        for tool in [
            "write_file",
            "run_command",
            "web_fetch",
            "computer_click",
            "computer_screenshot",
            "git_log",
            "local_read",
            "deploy_project",
            "not_a_tool",
            "Read_File",
        ] {
            let risk = SkillRisk::for_tools(&["read_file", tool]);
            assert!(!risk.auto_approve(), "{tool}");
        }
    }

    #[test]
    fn capabilities_are_the_union_of_the_tools_in_any_order() {
        let forward = SkillRisk::for_tools(&["web_fetch", "write_file"]);
        assert_eq!(forward, SkillRisk::for_tools(&["write_file", "web_fetch"]));
        assert!(forward.write && forward.network && !forward.shell);
        assert_eq!(forward.tier, ActionTier::A3);
        let json = forward.to_json(&["web_fetch".into(), "write_file".into()]);
        assert_eq!(json["auto_approve"], json!(false));
        assert_eq!(json["risk"], json!("write"));
        assert_eq!(json["network"], json!(true));
    }
}
