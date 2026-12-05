use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub(crate) fn in_set(set: &[&str], name: &str) -> bool {
    set.binary_search(&name).is_ok()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPolicy {
    #[serde(default)]
    pub risk: String,
    #[serde(default)]
    pub destructive: bool,
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub auto_approve: bool,
    #[serde(default)]
    pub sandbox: String,
    #[serde(default)]
    pub rollback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            risk: "write".into(),
            destructive: false,
            shell: false,
            network: false,
            auto_approve: false,
            sandbox: "workspace".into(),
            rollback: "none".into(),
            capability: None,
            scope: None,
        }
    }
}

impl ToolPolicy {
    pub fn risk(&self) -> &str {
        &self.risk
    }

    pub fn sandbox(&self) -> &str {
        if self.sandbox.is_empty() {
            "workspace"
        } else {
            &self.sandbox
        }
    }

    pub fn is_destructive(&self) -> bool {
        self.destructive || self.risk == "destructive"
    }

    pub fn read_only() -> Self {
        Self {
            risk: "read".into(),
            auto_approve: true,
            rollback: "none".into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyTable {
    #[serde(default)]
    pub tools: BTreeMap<String, ToolPolicy>,
    #[serde(default)]
    pub default: ToolPolicy,
    #[serde(default = "default_blocked_write_prefixes")]
    pub blocked_write_prefixes: Vec<String>,
}

pub fn default_blocked_write_prefixes() -> Vec<String> {
    let base = [
        "/etc/",
        "/usr/",
        "/bin/",
        "/sbin/",
        "/System/",
        "/private/etc/",
        "/Library/LaunchDaemons/",
        "/Library/LaunchAgents/",
    ]
    .into_iter()
    .map(String::from);
    #[cfg(windows)]
    let base = base.chain(
        [
            ("SystemRoot", r"C:\Windows"),
            ("ProgramFiles", r"C:\Program Files"),
            ("ProgramFiles(x86)", r"C:\Program Files (x86)"),
            ("ProgramData", r"C:\ProgramData"),
        ]
        .into_iter()
        .map(|(variable, fallback)| {
            let path = std::env::var(variable)
                .ok()
                .filter(|value| std::path::Path::new(value).is_absolute())
                .unwrap_or_else(|| fallback.to_owned());
            format!("{}/", path.trim_end_matches(['\\', '/']))
        }),
    );
    base.collect()
}

impl Default for PolicyTable {
    fn default() -> Self {
        Self {
            tools: BTreeMap::new(),
            default: ToolPolicy::default(),
            blocked_write_prefixes: default_blocked_write_prefixes(),
        }
    }
}

const PREFIX_CHECKED_WRITERS: [&str; 3] = ["edit_file", "local_write", "write_file"];

pub fn risk_level(policy: &ToolPolicy) -> &'static str {
    match policy.risk() {
        "read" => "low",
        "write" => "medium",
        "exec" | "destructive" => "high",
        _ => "medium",
    }
}

impl PolicyTable {
    pub fn get(&self, name: &str) -> &ToolPolicy {
        self.tools.get(name).unwrap_or(&self.default)
    }

    pub fn has(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn policy_for(&self, name: &str, args: &Map<String, Value>) -> ToolPolicy {
        if PREFIX_CHECKED_WRITERS.binary_search(&name).is_ok() {
            let path = match args.get("path") {
                Some(value) => lattice_agent_parse::parse::pystr::py_str(value),
                None => String::new(),
            }
            .replace('\\', "/");
            let blocked = if cfg!(windows) {
                crate::tools::local::is_blocked(&path, &self.blocked_write_prefixes)
            } else {
                self.blocked_write_prefixes.iter().any(|prefix| {
                    let normalized = prefix.trim_end_matches('/');
                    path == normalized || path.starts_with(&format!("{normalized}/"))
                })
            };
            if blocked {
                return ToolPolicy {
                    risk: "destructive".into(),
                    destructive: true,
                    shell: false,
                    network: false,
                    auto_approve: false,
                    sandbox: "system".into(),
                    rollback: "none".into(),
                    capability: None,
                    scope: None,
                };
            }
        }
        self.get(name).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_policy_is_pythons_tool_governance_default() {
        let policy = ToolPolicy::default();
        assert_eq!(policy.risk(), "write");
        assert_eq!(policy.sandbox(), "workspace");
        assert_eq!(policy.rollback, "none");
        assert!(!policy.auto_approve && !policy.destructive);
        assert!(!policy.shell && !policy.network);
    }

    #[test]
    fn an_empty_sandbox_reads_as_workspace() {
        let policy = ToolPolicy {
            sandbox: String::new(),
            ..ToolPolicy::default()
        };
        assert_eq!(policy.sandbox(), "workspace");
    }

    #[test]
    fn destructive_is_either_spelling() {
        assert!(ToolPolicy {
            destructive: true,
            ..ToolPolicy::default()
        }
        .is_destructive());
        assert!(ToolPolicy {
            risk: "destructive".into(),
            ..ToolPolicy::default()
        }
        .is_destructive());
        assert!(!ToolPolicy::read_only().is_destructive());
    }

    #[test]
    fn a_table_falls_back_to_its_own_default() {
        let mut table = PolicyTable::default();
        table
            .tools
            .insert("read_file".into(), ToolPolicy::read_only());
        assert_eq!(table.get("read_file").risk(), "read");
        assert!(table.has("read_file"));
        assert_eq!(table.get("not_a_tool").risk(), "write");
        assert!(!table.has("not_a_tool"));
    }

    #[test]
    fn a_write_to_a_blocked_system_prefix_becomes_a_destructive_policy() {
        let table = PolicyTable::default();
        let args = |path: &str| {
            serde_json::json!({"path": path})
                .as_object()
                .expect("object")
                .clone()
        };
        for blocked in [
            "/etc/hosts",
            "/etc",
            "\\etc\\hosts",
            "/Library/LaunchAgents/x.plist",
        ] {
            let policy = table.policy_for("write_file", &args(blocked));
            assert!(policy.is_destructive(), "{blocked}");
            assert_eq!(policy.sandbox(), "system");
            assert!(!policy.auto_approve);
        }
        for allowed in ["notes/a.md", "/etcetera/a.md", "", "/home/u/etc/a"] {
            assert!(
                !table
                    .policy_for("write_file", &args(allowed))
                    .is_destructive(),
                "{allowed}"
            );
        }
        assert!(!table
            .policy_for("read_file", &args("/etc/hosts"))
            .is_destructive());
        assert!(!table.policy_for("write_file", &Map::new()).is_destructive());
    }

    #[test]
    fn the_prefix_list_is_data_the_caller_can_replace() {
        let table = PolicyTable {
            blocked_write_prefixes: vec!["/srv/".into()],
            ..PolicyTable::default()
        };
        let args = serde_json::json!({"path": "/srv/x"})
            .as_object()
            .expect("object")
            .clone();
        assert!(table.policy_for("write_file", &args).is_destructive());
        let etc = serde_json::json!({"path": "/etc/hosts"})
            .as_object()
            .expect("object")
            .clone();
        assert!(!table.policy_for("write_file", &etc).is_destructive());
        assert_eq!(
            default_blocked_write_prefixes().len(),
            if cfg!(windows) { 12 } else { 8 }
        );
    }

    #[test]
    fn risk_levels_are_the_python_map_with_its_fallback() {
        let of = |risk: &str| {
            risk_level(&ToolPolicy {
                risk: risk.into(),
                ..ToolPolicy::default()
            })
        };
        assert_eq!(of("read"), "low");
        assert_eq!(of("write"), "medium");
        assert_eq!(of("exec"), "high");
        assert_eq!(of("destructive"), "high");
        assert_eq!(
            of("write_scoped"),
            "medium",
            "unmapped falls back to medium"
        );
        assert_eq!(of(""), "medium");
    }

    #[test]
    fn a_policy_round_trips_through_json_without_inventing_fields() {
        let json = r#"{"risk":"exec","shell":true,"sandbox":"system"}"#;
        let policy: ToolPolicy = serde_json::from_str(json).expect("partial policies parse");
        assert_eq!(policy.risk(), "exec");
        assert!(policy.shell && !policy.network);
        assert_eq!(policy.sandbox(), "system");
        let encoded = serde_json::to_value(&policy).expect("serialises");
        assert!(encoded.get("capability").is_none(), "absent stays absent");
    }
}
