//! The capability token behind every tool call.
//!
//! A run gets one token on the request of its user. Each call is checked against it and charged to
//! it, and whoever works for the run gets a narrower one. A change of roles or policy ends it.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_auth::capability::{
    process, Authority, Budget, Caller, CapabilityToken, Cost, Delegation, Grant, PathRoot,
    Refusal, Request, Scope, Touch, Verified, MAX_TTL,
};
use lattice_auth::TrustLabel;
use lattice_base::runtime::lock;
use serde_json::{Map, Value};

use super::args::coerced_str;
use super::host::{NativeCall, MUTATING_TOOLS, RENDER_TOOLS, WEB_AND_INSPECT_TOOLS};
use super::local::expanduser;
use super::native_readonly::READONLY_TOOLS;
use super::sandbox::{ToolError, Workspace};
use super::{authorize, CallScope};
use crate::kernel::policy::PolicyTable;

/// The right to call a tool of the catalog, such as one of an MCP server or a skill.
pub const EXTERNAL: &str = "external";

const HOST_HOLDER: &str = "host";
const RENEW_BEFORE: Duration = Duration::from_secs(60);
const WEB_PORTS: [u16; 2] = [443, 80];
const RUN_BUDGET: Budget = Budget {
    calls: 10_000,
    sent_bytes: 1 << 30,
    written_bytes: 4 << 30,
    model_tokens: 1 << 32,
};

tokio::task_local! {
    static HELD: Pass;
}

#[derive(Debug)]
struct State {
    token: CapabilityToken,
    left: Budget,
}

/// A token together with who holds it, as this process established it.
#[derive(Debug, Clone)]
pub struct Pass {
    authority: Arc<Authority>,
    principal: String,
    workspace: String,
    holder: String,
    /// What a new token is asked for, when this one belongs to the user of the run.
    renewed_from: Option<Scope>,
    epoch: u64,
    state: Arc<Mutex<State>>,
}

/// Runs `work` with `pass` as what every tool call in it is checked against.
pub async fn with_pass<F: Future>(pass: Pass, work: F) -> F::Output {
    HELD.scope(pass, work).await
}

/// The pass that this task holds.
pub fn held_here() -> Option<Pass> {
    HELD.try_with(Clone::clone).ok()
}

fn refused(tool: &str, refusal: Refusal) -> ToolError {
    let reason = match refusal {
        Refusal::OldEpoch => {
            "a role or policy changed after this run started, so it has to be started again".into()
        }
        other => other.to_string(),
    };
    ToolError::tool(format!("'{tool}' is not covered by this run: {reason}"))
}

/// Where the tools of one host may read and write.
#[derive(Debug, Clone, Copy)]
pub struct Places<'a> {
    pub workspace: &'a Workspace,
    pub brain_dir: &'a Path,
}

impl Places<'_> {
    /// Everything that `role` may do here.
    fn scope(&self, role: &str, policies: Option<&PolicyTable>) -> Result<Scope, Refusal> {
        let native = MUTATING_TOOLS
            .iter()
            .chain(&RENDER_TOOLS)
            .chain(&WEB_AND_INSPECT_TOOLS)
            .chain(&READONLY_TOOLS);
        let mut scope = Scope::default().tool(EXTERNAL)?;
        for tool in native {
            let allowed = policies
                .is_none_or(|table| authorize::check_role(tool, table.get(tool), role).is_ok());
            if allowed {
                scope = scope.tool(tool)?;
            }
        }
        for place in [self.workspace.root(), self.brain_dir] {
            let place = std::path::absolute(place).map_err(|_| Refusal::Path)?;
            scope = scope.read(&place)?.write(&place)?;
        }
        if !self.workspace.is_confined() {
            for folder in top_folders() {
                scope = scope.read(&folder)?.write(&folder)?;
            }
        }
        for port in WEB_PORTS {
            scope = scope.any_host(port)?;
        }
        Ok(scope.budget(RUN_BUDGET).delegations(2))
    }

    /// The files that a call is about to touch. One that the tool itself refuses is left out.
    fn files(&self, tool: &str, args: &Map<String, Value>) -> Vec<(bool, PathBuf)> {
        let inside = |key: &str, fallback: &str| {
            let given = coerced_str(args, key, fallback);
            self.workspace.resolve(&given).ok()
        };
        let anywhere = |key: &str| {
            let given = coerced_str(args, key, "");
            if self.workspace.is_confined() {
                return self.workspace.resolve(&given).ok();
            }
            std::path::absolute(expanduser(&given)).ok()
        };
        let brain = || std::path::absolute(self.brain_dir).ok();
        let touched = match tool {
            "write_file" | "edit_file" => vec![(true, inside("path", ""))],
            "todo_write" | "create_docx" | "create_pdf" | "create_pptx" | "create_xlsx" => {
                vec![(true, Some(self.workspace.root().to_path_buf()))]
            }
            "create_web_project" => vec![(true, inside("path", ""))],
            "run_command" | "build_project" | "deploy_project" => {
                vec![(false, inside("cwd", ".")), (true, inside("cwd", "."))]
            }
            "local_write" => vec![(true, anywhere("path"))],
            "local_read" | "local_list" => vec![(false, anywhere("path"))],
            "read_document" => vec![(
                false,
                inside("path", "")
                    .filter(|path| path.is_file())
                    .or_else(|| anywhere("path")),
            )],
            "knowledge_save" | "obsidian_save" => vec![(true, brain())],
            "knowledge_search" | "obsidian_search" | "knowledge_tree" | "obsidian_tree" => {
                vec![(false, brain())]
            }
            "code_usages" => vec![(false, inside("cwd", "."))],
            "git_status" | "git_diff" | "git_log" | "git_show" | "code_impact" => {
                vec![(false, inside("cwd", "."))]
            }
            "todo_read" => vec![(false, Some(self.workspace.root().to_path_buf()))],
            "list_dir" | "workspace_tree" | "read_file" | "grep" | "search_files"
            | "inspect_html" | "preview_url" => {
                vec![(false, inside("path", "."))]
            }
            _ => Vec::new(),
        };
        touched
            .into_iter()
            .filter_map(|(writes, path)| Some((writes, path?)))
            .collect()
    }
}

/// The folders at the top of every disk, since a token never covers a whole disk by itself.
///
/// One that the system keeps to itself, such as `System Volume Information`, is left out.
fn top_folders() -> Vec<PathBuf> {
    let disks: Vec<PathBuf> = if cfg!(windows) {
        ('A'..='Z')
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .collect()
    } else {
        vec![PathBuf::from("/")]
    };
    disks
        .iter()
        .filter_map(|disk| std::fs::read_dir(disk).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .filter(|path| path.is_dir() && PathRoot::new(path).is_ok())
        .collect()
}

fn named(value: Option<&str>, otherwise: &str) -> String {
    match value.map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => otherwise.to_owned(),
    }
}

impl Pass {
    /// The pass of a run that `scope` asked for, with everything its role allows.
    pub fn for_run(
        places: Places<'_>,
        role: &str,
        policies: Option<&PolicyTable>,
        scope: &CallScope,
        holder: &str,
    ) -> Result<Self, ToolError> {
        let issue = || {
            let authority = process()?;
            let epoch = authority.policy_epoch();
            let rights = places.scope(role, policies)?;
            let principal = named(scope.user_email.as_deref(), "local");
            let workspace = named(scope.workspace_id.as_deref(), "personal");
            let token = authority.issue(
                TrustLabel::UserDirect,
                Grant {
                    principal: principal.clone(),
                    workspace: workspace.clone(),
                    holder: holder.to_owned(),
                    scope: rights.clone(),
                    ttl: MAX_TTL,
                },
            )?;
            let left = rights.limit();
            Ok(Self {
                authority,
                principal,
                workspace,
                holder: holder.to_owned(),
                renewed_from: Some(rights),
                epoch,
                state: Arc::new(Mutex::new(State { token, left })),
            })
        };
        issue().map_err(|refusal| refused("run", refusal))
    }

    /// A narrower pass for someone who works for this one. It ends with it.
    pub fn delegate(
        &self,
        holder: &str,
        scope: Scope,
        ttl: Option<Duration>,
    ) -> Result<Self, Refusal> {
        let parent = self.token();
        let left = scope.limit();
        let token = self.authority.delegate(
            &parent,
            &self.caller(),
            Delegation {
                holder: holder.to_owned(),
                scope,
                ttl,
            },
        )?;
        Ok(Self {
            holder: holder.to_owned(),
            renewed_from: None,
            state: Arc::new(Mutex::new(State { token, left })),
            ..self.clone()
        })
    }

    pub fn verify(&self) -> Result<Verified, Refusal> {
        self.authority.verify(&self.token(), &self.caller())
    }

    /// Ends this pass and every one made from it.
    pub fn revoke(&self) -> Result<(), Refusal> {
        self.authority.revoke(&self.token())
    }

    fn caller(&self) -> Caller<'_> {
        Caller {
            principal: &self.principal,
            workspace: &self.workspace,
            holder: &self.holder,
        }
    }

    fn token(&self) -> CapabilityToken {
        lock(&self.state).token.clone()
    }

    /// Asks for a new token before the old one runs out, with what is left of the budget.
    ///
    /// Only the pass of a run does this, and never across a change of policy.
    fn renew(&self) -> Result<(), Refusal> {
        let Some(scope) = &self.renewed_from else {
            return Ok(());
        };
        match self.verify() {
            Ok(verified) if verified.remaining > RENEW_BEFORE => return Ok(()),
            Ok(_) | Err(Refusal::Expired) => {}
            Err(other) => return Err(other),
        }
        if self.authority.policy_epoch() != self.epoch {
            return Err(Refusal::OldEpoch);
        }
        let mut state = lock(&self.state);
        state.token = self.authority.issue(
            TrustLabel::UserDirect,
            Grant {
                principal: self.principal.clone(),
                workspace: self.workspace.clone(),
                holder: self.holder.clone(),
                scope: scope.clone().budget(state.left),
                ttl: MAX_TTL,
            },
        )?;
        Ok(())
    }

    /// Allows one call and returns where its files really are.
    pub fn authorize(
        &self,
        tool: &str,
        touches: &[Touch<'_>],
        cost: Cost,
    ) -> Result<Vec<PathBuf>, ToolError> {
        let ask = || {
            self.renew()?;
            let request = Request {
                tool,
                touches,
                cost,
            };
            let allowed = self
                .authority
                .authorize(&self.token(), &self.caller(), &request)?;
            lock(&self.state).left = allowed.left;
            Ok(allowed.files)
        };
        ask().map_err(|refusal| refused(tool, refusal))
    }
}

/// Checks a call of a native tool. A call that no run makes is one that the host makes for its
/// user, and gets a pass of its own.
pub fn check(
    places: Places<'_>,
    role: &str,
    call: &NativeCall<'_>,
) -> Result<Vec<PathBuf>, ToolError> {
    let pass = match held_here() {
        Some(pass) => pass,
        None => Pass::for_run(places, role, None, call.scope, HOST_HOLDER)?,
    };
    if !is_scoped(call.tool) {
        return Ok(Vec::new());
    }
    let files = places.files(call.tool, call.args);
    let touches: Vec<Touch<'_>> = files
        .iter()
        .map(|(writes, path)| {
            if *writes {
                Touch::Write(path)
            } else {
                Touch::Read(path)
            }
        })
        .collect();
    let written = files.iter().any(|(writes, _)| *writes);
    let content = call.args.get("content").and_then(Value::as_str);
    let cost = Cost {
        written_bytes: content
            .filter(|_| written)
            .map_or(0, |text| text.len() as u64),
        ..Cost::default()
    };
    pass.authorize(call.tool, &touches, cost)
}

/// A name that no scope knows is refused as unknown by the tools themselves.
fn is_scoped(tool: &str) -> bool {
    MUTATING_TOOLS
        .iter()
        .chain(&RENDER_TOOLS)
        .chain(&WEB_AND_INSPECT_TOOLS)
        .chain(&READONLY_TOOLS)
        .any(|known| *known == tool)
}

/// Checks a call of a tool from the catalog.
pub fn check_external(name: &str) -> Result<(), ToolError> {
    match held_here() {
        Some(pass) => pass
            .authorize(EXTERNAL, &[], Cost::default())
            .map(|_| ())
            .map_err(|error| ToolError::tool(format!("{name}: {}", error.message))),
        None => Ok(()),
    }
}

/// Checks one connection of a web tool, before it is opened. Every redirect is a new one.
pub fn check_host(tool: &str, host: &str, port: u16) -> Result<(), ToolError> {
    match held_here() {
        Some(pass) => pass
            .authorize(tool, &[Touch::Connect { host, port }], Cost::default())
            .map(|_| ()),
        None => Ok(()),
    }
}
