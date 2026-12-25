use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::json;

use super::desk::Standing;
use super::rules::Caller;
use crate::audit::record_in_chain;
use crate::{normalize_email, tenant_of_user, AuditRisk, UserStore};

/// The rule named when the policy of a managed machine cannot be read.
pub const UNREADABLE: &str = "policy-unreadable";
const CATALOG_PREFIX: &str = "mcp.";
const LOCAL_USER: &str = "local";

type Route = (&'static str, &'static str);

/// Tools whose own address answers GET. All others are posted to.
const ASKED_WITH_GET: [&str; 6] = [
    "chrome_status",
    "computer_use_status",
    "git_status",
    "knowledge_tree",
    "network_status",
    "obsidian_tree",
];

const GRAPH_SEARCH: [Route; 8] = [
    ("GET", "/api/search/keyword"),
    ("GET", "/api/search/vector"),
    ("GET", "/api/search/hybrid"),
    ("GET", "/knowledge-graph/search"),
    ("GET", "/knowledge-graph/documents"),
    ("GET", "/rust/search/keyword"),
    ("GET", "/rust/search/vector"),
    ("GET", "/rust/search/hybrid"),
];

struct InForce {
    standing: Standing,
    data_dir: PathBuf,
}

static IN_FORCE: Mutex<Option<InForce>> = Mutex::new(None);

/// Somebody on whose behalf a tool is about to run.
#[derive(Debug, Clone, Copy)]
pub struct ToolCaller<'a> {
    /// The account, or nothing for the owner of a machine without accounts.
    pub email: Option<&'a str>,
    /// The role that the account had when the work began. What it has now goes first.
    pub role: &'a str,
}

/// Makes the tools of this process follow the policy too.
pub(super) fn enforce(standing: &Standing, data_dir: &Path) {
    let held = match standing {
        Standing::Free => None,
        standing => Some(InForce {
            standing: standing.clone(),
            data_dir: data_dir.to_path_buf(),
        }),
    };
    *IN_FORCE.lock().unwrap_or_else(PoisonError::into_inner) = held;
}

/// Whether a policy is in force that [`refuse_tool`] would have to look at.
pub fn watches_tools() -> bool {
    let held = IN_FORCE.lock().unwrap_or_else(PoisonError::into_inner);
    match held.as_ref().map(|held| &held.standing) {
        Some(Standing::Managed(policy)) => !policy.deny.is_empty(),
        Some(Standing::Broken(_)) => true,
        Some(Standing::Free) | None => false,
    }
}

/// The name of a tool without the marks of the catalog that offers it.
fn bare(tool: &str) -> &str {
    tool.strip_prefix(CATALOG_PREFIX).unwrap_or(tool)
}

/// Addresses of the API that do the same as a tool, besides its own.
fn same_as(tool: &str) -> &'static [Route] {
    match tool {
        "local_list" => &[
            ("POST", "/local/list"),
            ("GET", "/local/list"),
            ("POST", "/knowledge-graph/local/tree"),
        ],
        "local_read" => &[("POST", "/local/read"), ("GET", "/local/serve")],
        "local_write" => &[("POST", "/local/write")],
        "read_document" => &[
            ("POST", "/tools/read_file"),
            ("POST", "/local/read"),
            ("GET", "/local/serve"),
        ],
        "knowledge_search" | "obsidian_search" => &[
            ("POST", "/tools/knowledge_search"),
            ("POST", "/tools/obsidian_search"),
        ],
        "knowledge_tree" | "obsidian_tree" => &[
            ("GET", "/tools/knowledge_tree"),
            ("GET", "/tools/obsidian_tree"),
        ],
        "knowledge_save" | "obsidian_save" => &[
            ("POST", "/tools/knowledge_save"),
            ("POST", "/tools/obsidian_save"),
        ],
        "code_usages" | "code_impact" => &[
            ("POST", "/agents/api/code/outline"),
            ("POST", "/tools/grep"),
        ],
        "graph_ingest" => &[("POST", "/knowledge-graph/ingest")],
        "web_fetch" => &[("POST", "/api/browser/read-url")],
        "sandbox_exec" => &[("POST", "/tools/run_command")],
        "apply_patch" => &[("POST", "/tools/edit_file"), ("POST", "/tools/write_file")],
        "computer_screenshot" | "computer_ui_inspect" => &[
            ("GET", "/cu/screenshot"),
            ("GET", "/api/screen/state"),
            ("POST", "/cu/agent"),
        ],
        "computer_status" => &[("GET", "/tools/computer_use_status")],
        tool if tool.starts_with("computer_") && tool != "computer_use_status" => {
            &[("POST", "/cu/agent")]
        }
        _ => &[],
    }
}

/// Every request that would do what this tool does.
fn requests(tool: &str) -> Vec<(&'static str, String)> {
    let name = bare(tool);
    let method = if ASKED_WITH_GET.contains(&name) {
        "GET"
    } else {
        "POST"
    };
    let mut requests = vec![(method, format!("/tools/{name}"))];
    let also = same_as(name).iter().chain(if name == "knowledge_search" {
        GRAPH_SEARCH.iter()
    } else {
        [].iter()
    });
    requests.extend(also.map(|(method, path)| (*method, (*path).to_owned())));
    if name != tool {
        requests.push(("POST", "/mcp/call".to_owned()));
    }
    if let Some(skill) = name.strip_prefix("skill.") {
        requests.push(("GET", format!("/skills/{skill}")));
        requests.push(("GET", format!("/workspace/skills/{skill}")));
    }
    requests
}

/// Refuses a tool that the organization's policy forbids to this person, and records that.
///
/// A rule names addresses of the API. It holds for a tool when it forbids any request that does
/// the same, so that an agent, a workflow or a connected program is no way around it. This reads
/// the accounts from disk.
pub fn refuse_tool(tool: &str, caller: ToolCaller<'_>) -> Result<(), String> {
    let (standing, data_dir) = {
        let held = IN_FORCE.lock().unwrap_or_else(PoisonError::into_inner);
        match held.as_ref() {
            Some(held) => (held.standing.clone(), held.data_dir.clone()),
            None => return Ok(()),
        }
    };
    let email = caller
        .email
        .map(str::trim)
        .filter(|email| !email.is_empty() && *email != LOCAL_USER);
    let users = UserStore::new(&data_dir).load();
    let account = email.and_then(|email| {
        users
            .get(&normalize_email(email))
            .or_else(|| users.get(email))
            .or_else(|| users.by_id(email).map(|(_, record)| record))
    });
    let role = account
        .and_then(|account| account.get("role"))
        .and_then(serde_json::Value::as_str)
        .filter(|role| !role.is_empty())
        .unwrap_or(caller.role);
    let role = crate::normalize_role(role);
    let rule = match standing {
        Standing::Free => None,
        Standing::Broken(_) => (!matches!(role, "owner" | "admin")).then(|| UNREADABLE.to_owned()),
        Standing::Managed(policy) => {
            let tenant = account.and_then(tenant_of_user);
            requests(tool).iter().find_map(|(method, path)| {
                let asked = Caller {
                    method,
                    path,
                    role,
                    email: email.unwrap_or_default(),
                    tenant: tenant.as_deref(),
                    now: lattice_base::pytime::unix_secs_now(),
                };
                policy.denies(&asked).map(|rule| rule.id.clone())
            })
        }
    };
    let Some(rule) = rule else {
        return Ok(());
    };
    let event = json!({
        "user_email": email,
        "role": role,
        "tool": tool,
        "rule": rule,
    });
    let event = event.as_object().cloned().unwrap_or_default();
    if let Err(error) = record_in_chain(&data_dir, "org_policy_denied", event, AuditRisk::Low) {
        tracing::error!(target: "lattice_audit", %error, "a refusal could not be recorded");
    }
    Err(format!(
        "Your organization's policy does not allow '{tool}' (rule {rule})."
    ))
}
