use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use lattice_auth::step_proof::{RunProof, StepClaim, StepEnd};
use lattice_auth::TrustLabel;
use serde_json::{Map, Value};

use super::bench::CodeBench;
use super::capability::Pass;
use super::code_index::CodeIndex;
use super::formats::DocumentFormats;
use super::journal::{ActionNote, RunJournal};
use super::native_readonly::{self, ReadContext, ReadOutcome};
use super::pointer::{self, PointerActuator};
use super::sources::{Lender, SourceBook};
use super::{
    authorize, capability, desktop, files, local, proof, render, scaffold, shell, vault, web,
};
use crate::kernel::policy::{PolicyTable, ToolPolicy};
use crate::seam::worker::{ToolOutcome, WorkerClient};
use crate::tools::sandbox::{ToolError, Workspace};

pub const MUTATING_TOOLS: [&str; 18] = [
    "build_project",
    "computer_click",
    "computer_drag",
    "computer_key",
    "computer_move",
    "computer_open_app",
    "computer_open_url",
    "computer_scroll",
    "computer_type",
    "create_web_project",
    "deploy_project",
    "edit_file",
    "knowledge_save",
    "local_write",
    "obsidian_save",
    "run_command",
    "todo_write",
    "write_file",
];

pub const RENDER_TOOLS: [&str; 4] = ["create_docx", "create_pdf", "create_pptx", "create_xlsx"];

pub const WEB_AND_INSPECT_TOOLS: [&str; 3] = ["computer_ui_inspect", "web_fetch", "web_search"];

pub fn is_native(tool: &str) -> bool {
    if native_readonly::is_readonly(tool) {
        return native_readonly::runs_natively(tool);
    }
    crate::kernel::policy::in_set(&MUTATING_TOOLS, tool)
        || crate::kernel::policy::in_set(&RENDER_TOOLS, tool)
        || crate::kernel::policy::in_set(&WEB_AND_INSPECT_TOOLS, tool)
}

#[derive(Debug, Clone, Default)]
pub struct CallScope {
    pub user_email: Option<String>,
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct NativeCall<'a> {
    pub tool: &'a str,
    pub args: &'a Map<String, Value>,
    pub policy: &'a ToolPolicy,
    pub scope: &'a CallScope,
    /// The least trusted text the decision to make this call rests on.
    pub origin: TrustLabel,
}

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = ToolOutcome> + Send + 'a>>;

pub trait ToolHost: std::fmt::Debug + Send + Sync {
    fn handles(&self, tool: &str) -> bool;
    fn execute<'a>(&'a self, call: NativeCall<'a>) -> ToolFuture<'a>;

    /// The document formats whose files only change after a review.
    fn formats(&self) -> Option<&Arc<dyn DocumentFormats>> {
        None
    }

    /// Where the calls of this host are recorded.
    fn hooks(&self) -> Option<&Arc<dyn HookSink>> {
        None
    }

    /// The window in front as named elements, when the desktop can be read here.
    fn screen_outline(
        &self,
    ) -> lattice_harness_api::BoxFuture<'_, Option<lattice_control_core::ScreenOutline>> {
        Box::pin(async { None })
    }

    /// Where code of the workspace is run.
    fn bench(&self) -> Option<&Arc<CodeBench>> {
        None
    }

    /// What a run for `scope` may do here, or nothing when each call gets a pass of its own.
    fn pass(
        &self,
        _scope: &CallScope,
        _holder: &str,
        _policies: &PolicyTable,
    ) -> Result<Option<Pass>, ToolError> {
        Ok(None)
    }
}

pub trait HookSink: std::fmt::Debug + Send + Sync {
    fn pre_tool(&self, tool: &str, arg_keys: &[String], scope: &CallScope) -> Result<(), String>;
    /// Records a call that changes something before it runs. On an error the call must not run.
    fn record_before(
        &self,
        run: &RunProof,
        claim: &StepClaim,
        scope: &CallScope,
    ) -> Result<(), String>;
    /// Records how the call recorded last ended.
    fn record_after(&self, run: &RunProof, end: &StepEnd, scope: &CallScope) -> Result<(), String>;
    fn post_tool(&self, tool: &str, status: &str, detail: &str, scope: &CallScope);
}

#[derive(Debug, Clone)]
pub struct ToolConfig {
    pub brain_dir: PathBuf,
    pub role: String,
    pub blocked_write_prefixes: Vec<String>,
    pub native_readonly: bool,
}

pub const NATIVE_READONLY_ENV: &str = "LATTICEAI_NATIVE_READONLY";

impl Default for ToolConfig {
    fn default() -> Self {
        Self {
            brain_dir: vault::default_brain_dir(),
            role: "user".into(),
            blocked_write_prefixes: crate::kernel::policy::default_blocked_write_prefixes(),
            native_readonly: false,
        }
    }
}

impl ToolConfig {
    pub fn from_env() -> Self {
        let disabled = std::env::var(NATIVE_READONLY_ENV).is_ok_and(|raw| {
            matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            )
        });
        Self {
            native_readonly: !disabled,
            ..Self::default()
        }
    }

    pub fn with_native_readonly(mut self, enabled: bool) -> Self {
        self.native_readonly = enabled;
        self
    }

    pub fn with_role(mut self, role: Option<String>) -> Self {
        if let Some(role) = role {
            self.role = role;
        }
        self
    }

    pub fn with_blocked_write_prefixes(mut self, prefixes: Vec<String>) -> Self {
        self.blocked_write_prefixes = prefixes;
        self
    }
}

#[derive(Debug, Clone)]
pub struct NativeTools {
    workspace: Workspace,
    config: ToolConfig,
    worker: WorkerClient,
    hooks: Option<Arc<dyn HookSink>>,
    pointer: Option<Arc<dyn PointerActuator>>,
    formats: Option<Arc<dyn DocumentFormats>>,
    sources: Option<Arc<dyn SourceBook>>,
    code: Arc<CodeIndex>,
    bench: Option<Arc<CodeBench>>,
}

impl NativeTools {
    pub fn new(workspace: Workspace, config: ToolConfig, worker: WorkerClient) -> Self {
        Self {
            workspace,
            config,
            worker,
            hooks: None,
            pointer: None,
            formats: None,
            sources: None,
            code: Arc::default(),
            bench: None,
        }
    }

    pub fn with_formats(mut self, formats: Arc<dyn DocumentFormats>) -> Self {
        self.formats = Some(formats);
        self
    }

    /// Lends the knowledge that documents rest on.
    pub fn with_sources(mut self, sources: Arc<dyn SourceBook>) -> Self {
        self.sources = Some(sources);
        self
    }

    /// Without a bench no code of the workspace is run at all.
    pub fn with_bench(mut self, bench: Arc<CodeBench>) -> Self {
        self.bench = Some(bench);
        self
    }

    /// Shares a code index, so that later runs only read what changed.
    pub fn with_code_index(mut self, code: Arc<CodeIndex>) -> Self {
        self.code = code;
        self
    }

    pub fn with_pointer(mut self, pointer: Arc<dyn PointerActuator>) -> Self {
        self.pointer = Some(pointer);
        self
    }

    pub fn worker(&self) -> &WorkerClient {
        &self.worker
    }

    pub fn with_hooks(mut self, hooks: Arc<dyn HookSink>) -> Self {
        self.hooks = Some(hooks);
        self
    }

    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub fn config(&self) -> &ToolConfig {
        &self.config
    }

    /// Where the tools of this host read and write.
    pub fn places(&self) -> capability::Places<'_> {
        capability::Places {
            workspace: &self.workspace,
            brain_dir: &self.config.brain_dir,
        }
    }

    async fn run(&self, call: NativeCall<'_>) -> Result<Value, ToolError> {
        authorize::check_role(call.tool, call.policy, &self.config.role)?;
        authorize::check_organization(call.tool, call.scope, &self.config.role).await?;
        if matches!(call.tool, "computer_open_app" | "computer_open_url")
            && (call.policy.auto_approve || call.policy.risk() == "read")
        {
            return Err(ToolError::tool("Desktop launch requires explicit approval"));
        }
        let files = capability::check(self.places(), &self.config.role, &call)?;
        if let Some(hooks) = &self.hooks {
            let keys: Vec<String> = call.args.keys().cloned().collect();
            if let Err(reason) = pre_tool(hooks, call.tool, keys, call.scope).await {
                let reason = if reason.is_empty() {
                    format!("Tool '{}' blocked by a pre_tool hook.", call.tool)
                } else {
                    reason
                };
                return Err(ToolError::tool(reason));
            }
        }
        let tier = action_tier(call.policy);
        let target = proof::Target {
            tool: call.tool,
            file: files.first(),
            root: self.workspace.root(),
            args: call.args,
        };
        let recorded = match (&self.hooks, tier) {
            (Some(hooks), Some(tier)) => {
                let found = target.observe(self.desktop_state(call.tool).await).await;
                Some(proof::begin(hooks, tier, call, found).await?)
            }
            _ => None,
        };
        let journal = match (self.workspace.journal(), tier) {
            (Some(journal), Some(tier)) => {
                let note = ActionNote {
                    tool: call.tool.to_string(),
                    tier,
                    ui: self.desktop_state(call.tool).await,
                };
                let opened = Arc::clone(journal);
                blocking(move || opened.begin(&note).map(|()| Value::Null)).await?;
                Some(Arc::clone(journal))
            }
            _ => None,
        };
        let mut outcome = match (call.tool, files.first()) {
            ("local_read" | "local_list" | "local_write" | "read_document", Some(real)) => {
                let mut args = call.args.clone();
                args.insert("path".into(), Value::String(real.display().to_string()));
                self.dispatch(NativeCall {
                    args: &args,
                    ..call
                })
                .await
            }
            _ => self.dispatch(call).await,
        };
        if let Some(journal) = journal {
            let (ok, ui) = (outcome.is_ok(), self.desktop_state(call.tool).await);
            blocking(move || {
                journal.end(ok, ui);
                Ok(Value::Null)
            })
            .await?;
        }
        if let Some(recorded) = recorded {
            let left = target.observe(self.desktop_state(call.tool).await).await;
            outcome = recorded.end(&target, outcome, left).await;
        }
        if let Some(hooks) = &self.hooks {
            let (status, detail) = match &outcome {
                Ok(_) => ("ok", String::new()),
                Err(error) => ("error", error.message.clone()),
            };
            post_tool(hooks, call.tool, status, detail, call.scope).await;
        }
        outcome
    }

    /// What the desktop shows around an action on it.
    async fn desktop_state(&self, tool: &str) -> Option<Value> {
        match &self.pointer {
            Some(pointer) if tool.starts_with("computer_") => pointer.ui_state().await,
            _ => None,
        }
    }

    async fn dispatch(&self, call: NativeCall<'_>) -> Result<Value, ToolError> {
        self.refuse_unreviewed(call)?;
        match call.tool {
            "write_file" => self.blocking(call.args, files::write_file).await,
            "edit_file" => self.blocking(call.args, files::edit_file).await,
            "todo_write" => self.blocking(call.args, files::todo_write).await,
            "create_web_project" => self.blocking(call.args, scaffold::create_web_project).await,
            "knowledge_save" => {
                let journal = self.journal();
                self.in_vault_scoped(call.args, call.scope, move |dir, args| {
                    vault::knowledge_save_journaled(journal, dir, args)
                })
                .await
            }
            "obsidian_save" => {
                let journal = self.journal();
                self.in_vault_scoped(call.args, call.scope, move |dir, args| {
                    vault::obsidian_save_journaled(journal, dir, args)
                })
                .await
            }
            "local_write" => {
                let prefixes = self.config.blocked_write_prefixes.clone();
                let args = call.args.clone();
                let workspace = self.workspace.clone();
                blocking(move || {
                    if workspace.is_confined() {
                        local::local_write_confined(&workspace, &prefixes, &args)
                    } else {
                        let journal = workspace.journal().map(AsRef::as_ref);
                        local::local_write_journaled(journal, &prefixes, &args)
                    }
                })
                .await
            }
            "run_command" => shell::run_command(&self.workspace, call.args).await,
            "build_project" => {
                shell::build_project(&self.workspace, self.bench.as_deref(), call.args).await
            }
            "deploy_project" => {
                shell::deploy_project(&self.workspace, self.bench.as_deref(), call.args).await
            }
            "computer_screenshot" => match &self.pointer {
                Some(pointer) => pointer.screenshot().await,
                None => native_readonly::computer_screenshot().await,
            },
            "computer_open_app" => desktop::computer_open_app(call.args).await,
            "computer_open_url" => desktop::computer_open_url(call.args).await,
            "computer_ui_inspect" => desktop::computer_ui_inspect(call.args).await,
            "web_fetch" => web::web_fetch(call.args).await,
            "web_search" => web::web_search(call.args).await,
            "computer_status" if self.pointer_status_is_native() => {
                Ok(pointer::pointer_status(self.pointer.as_ref()))
            }
            pointer if crate::kernel::policy::in_set(&pointer::POINTER_TOOLS, pointer) => {
                let behalf = pointer::OnBehalf {
                    scope: call.scope,
                    origin: call.origin,
                };
                pointer::pointer_tool(self.pointer.as_ref(), pointer, call.args, behalf).await
            }
            reader if native_readonly::is_readonly(reader) => self.read_only(call).await,
            creator if render::is_creator(creator) => {
                let (creator, scope) = (creator.to_string(), call.scope.clone());
                let (formats, sources) = (self.formats.clone(), self.sources.clone());
                let role = self.config.role.clone();
                self.blocking(call.args, move |workspace, args| {
                    let lender = Lender {
                        workspace,
                        formats: formats.as_deref(),
                        book: sources.as_deref(),
                        scope: &scope,
                        role: &role,
                    };
                    render::create_document(lender, &creator, args)
                })
                .await
            }
            other => Err(ToolError::tool(format!("Unknown tool: {other}"))),
        }
    }

    /// Documents that are not plain text change only through a reviewed proposal.
    fn refuse_unreviewed(&self, call: NativeCall<'_>) -> Result<(), ToolError> {
        let writes = matches!(call.tool, "write_file" | "edit_file" | "local_write");
        let Some(formats) = self.formats.as_ref().filter(|_| writes) else {
            return Ok(());
        };
        let path = native_readonly::str_arg(call.args, "path", "");
        let exists = self.workspace.resolve(&path).is_ok_and(|at| at.exists())
            || std::path::Path::new(&path).exists();
        if formats.is_staged(&path) && exists {
            return Err(ToolError::tool(format!(
                "{path} can only be changed by a reviewed change proposal."
            )));
        }
        Ok(())
    }

    async fn read_only(&self, call: NativeCall<'_>) -> Result<Value, ToolError> {
        let ctx = ReadContext {
            workspace: self.workspace.clone(),
            brain_dir: self.config.brain_dir.clone(),
            user_email: call.scope.user_email.clone(),
            workspace_id: call.scope.workspace_id.clone(),
            formats: self.formats.clone(),
            sources: self.sources.clone(),
            code: Arc::clone(&self.code),
        };
        match native_readonly::dispatch(&ctx, call.tool, call.args).await? {
            ReadOutcome::Done(value) => Ok(value),
            ReadOutcome::Unsupported(message) => Err(ToolError::tool(message)),
        }
    }

    fn pointer_status_is_native(&self) -> bool {
        self.pointer.is_some()
    }

    fn journal(&self) -> Option<Arc<dyn RunJournal>> {
        self.workspace.journal().cloned()
    }

    async fn blocking<F>(&self, args: &Map<String, Value>, tool: F) -> Result<Value, ToolError>
    where
        F: FnOnce(&Workspace, &Map<String, Value>) -> Result<Value, ToolError> + Send + 'static,
    {
        let workspace = self.workspace.clone();
        let args = args.clone();
        blocking(move || tool(&workspace, &args)).await
    }

    async fn in_vault_scoped<F>(
        &self,
        args: &Map<String, Value>,
        scope: &CallScope,
        tool: F,
    ) -> Result<Value, ToolError>
    where
        F: FnOnce(&std::path::Path, &Map<String, Value>) -> Result<Value, ToolError>
            + Send
            + 'static,
    {
        let brain_dir = self.config.brain_dir.clone();
        let mut args = args.clone();
        if let Some(ref user) = scope.user_email {
            if !user.trim().is_empty() {
                args.insert("user_email".into(), Value::String(user.clone()));
            }
        }
        if let Some(ref ws) = scope.workspace_id {
            if !ws.trim().is_empty() {
                args.insert("workspace_id".into(), Value::String(ws.clone()));
            }
        }
        blocking(move || tool(&brain_dir, &args)).await
    }
}

async fn pre_tool(
    hooks: &Arc<dyn HookSink>,
    tool: &str,
    keys: Vec<String>,
    scope: &CallScope,
) -> Result<(), String> {
    let (hooks, tool, scope) = (Arc::clone(hooks), tool.to_string(), scope.clone());
    match tokio::task::spawn_blocking(move || hooks.pre_tool(&tool, &keys, &scope)).await {
        Ok(verdict) => verdict,
        Err(error) => Err(format!("the pre_tool hook did not finish: {error}")),
    }
}

/// The audit tier of a call that changes something; `None` for a read.
pub(crate) fn action_tier(policy: &ToolPolicy) -> Option<&'static str> {
    if policy.is_destructive() || policy.shell || policy.risk() == "exec" {
        Some("A4")
    } else if policy.risk() == "read" {
        None
    } else {
        Some("A3")
    }
}

async fn post_tool(
    hooks: &Arc<dyn HookSink>,
    tool: &str,
    status: &str,
    detail: String,
    scope: &CallScope,
) {
    let (hooks, tool, status, scope) = (
        Arc::clone(hooks),
        tool.to_string(),
        status.to_string(),
        scope.clone(),
    );
    let _ = tokio::task::spawn_blocking(move || {
        hooks.post_tool(&tool, &status, &detail, &scope);
    })
    .await;
}

async fn blocking<F>(tool: F) -> Result<Value, ToolError>
where
    F: FnOnce() -> Result<Value, ToolError> + Send + 'static,
{
    match tokio::task::spawn_blocking(tool).await {
        Ok(result) => result,
        Err(join) => Err(ToolError::tool(format!("native tool task failed: {join}"))),
    }
}

impl ToolHost for NativeTools {
    fn screen_outline(
        &self,
    ) -> lattice_harness_api::BoxFuture<'_, Option<lattice_control_core::ScreenOutline>> {
        match &self.pointer {
            Some(pointer) => pointer.outline(),
            None => Box::pin(async { None }),
        }
    }

    fn hooks(&self) -> Option<&Arc<dyn HookSink>> {
        self.hooks.as_ref()
    }

    fn bench(&self) -> Option<&Arc<CodeBench>> {
        self.bench.as_ref()
    }

    fn formats(&self) -> Option<&Arc<dyn DocumentFormats>> {
        self.formats.as_ref()
    }

    fn handles(&self, tool: &str) -> bool {
        if tool == "computer_screenshot"
            || (tool == "computer_status" && self.pointer_status_is_native())
        {
            return true;
        }
        if native_readonly::is_readonly(tool) {
            return self.config.native_readonly && native_readonly::runs_natively(tool);
        }
        is_native(tool)
    }

    fn pass(
        &self,
        scope: &CallScope,
        holder: &str,
        policies: &PolicyTable,
    ) -> Result<Option<Pass>, ToolError> {
        let role = &self.config.role;
        Pass::for_run(self.places(), role, Some(policies), scope, holder).map(Some)
    }

    fn execute<'a>(&'a self, call: NativeCall<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            match self.run(call).await {
                Ok(result) => ToolOutcome::Result(result),
                Err(error) => ToolOutcome::Error(error.message),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn host() -> (tempfile::TempDir, NativeTools) {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path().join("agent_workspace")).expect("workspace");
        let config = ToolConfig {
            brain_dir: dir.path().join("brain"),
            role: "owner".into(),
            ..ToolConfig::default()
        };
        let host = NativeTools::new(workspace, config, WorkerClient::new("http://127.0.0.1:1"));
        (dir, host)
    }

    fn call<'a>(
        tool: &'a str,
        args: &'a Map<String, Value>,
        policy: &'a ToolPolicy,
        scope: &'a CallScope,
    ) -> NativeCall<'a> {
        NativeCall {
            tool,
            args,
            policy,
            scope,
            origin: TrustLabel::UserDirect,
        }
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[test]
    fn the_native_set_is_the_verdict_table_and_nothing_else() {
        assert_eq!(MUTATING_TOOLS.len(), 18);
        assert_eq!(RENDER_TOOLS.len(), 4);
        for table in [MUTATING_TOOLS.to_vec(), RENDER_TOOLS.to_vec()] {
            let mut sorted = table.clone();
            sorted.sort_unstable();
            assert_eq!(table, sorted, "the tables are binary-searched");
        }
        for compute in ["vision_analyze", "clear_history", "knowledge_graph_search"] {
            assert!(!is_native(compute), "{compute} stays a worker call");
        }
        for reader in native_readonly::READONLY_TOOLS {
            if matches!(reader, "computer_status" | "computer_screenshot") {
                continue;
            }
            assert!(is_native(reader), "{reader} runs natively");
        }
        assert_eq!(
            is_native("computer_status"),
            native_readonly::bridge_configured(),
            "pointer status is only native over the loopback bridge"
        );
        for mutating in MUTATING_TOOLS.iter().chain(RENDER_TOOLS.iter()) {
            assert!(is_native(mutating), "{mutating}");
        }
    }

    #[test]
    fn the_six_pointer_tools_run_natively() {
        assert_eq!(pointer::POINTER_TOOLS.len(), 6);
        for tool in pointer::POINTER_TOOLS {
            assert!(
                crate::kernel::policy::in_set(&MUTATING_TOOLS, tool),
                "{tool}"
            );
            assert!(is_native(tool), "{tool} actuates through the native driver");
        }
        assert_eq!(
            MUTATING_TOOLS.iter().filter(|tool| is_native(tool)).count(),
            18,
            "every mutating handler runs here"
        );
    }

    #[derive(Debug)]
    struct Granted;

    impl PointerActuator for Granted {
        fn status(&self) -> Value {
            json!({"available": true, "mode": "native"})
        }

        fn actuate<'a>(
            &'a self,
            _request: pointer::PointerRequest<'a>,
        ) -> pointer::PointerFuture<'a> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn a_wired_actuator_clicks_and_answers_computer_status() {
        let _bridge = crate::tools::desktop::tests::BRIDGE_ENV_LOCK.lock().await;
        let (_dir, host) = host();
        let policy = ToolPolicy::default();
        let scope = CallScope::default();
        let click = args(json!({"x": 4, "y": 6}));
        assert_eq!(
            host.execute(call("computer_click", &click, &policy, &scope))
                .await,
            ToolOutcome::Error(pointer::NO_POINTER_CONTROL.into())
        );
        let wired = host.clone().with_pointer(Arc::new(Granted));
        assert_eq!(
            wired
                .execute(call("computer_click", &click, &policy, &scope))
                .await,
            ToolOutcome::Result(
                json!({"action": "click", "x": 4, "y": 6, "button": "left", "double": false})
            )
        );
        assert!(wired.handles("computer_status"));
        assert_eq!(
            wired
                .execute(call("computer_status", &Map::new(), &policy, &scope))
                .await,
            ToolOutcome::Result(json!({"available": true, "mode": "native"}))
        );
        assert!(wired.worker().origin().starts_with("http://"));
    }

    #[tokio::test]
    async fn a_write_runs_natively_and_reports_the_handler_result() {
        let (_dir, host) = host();
        let policy = ToolPolicy::default();
        let scope = CallScope::default();
        let arguments = args(json!({"path": "note.md", "content": "hello"}));
        let outcome = host
            .execute(call("write_file", &arguments, &policy, &scope))
            .await;
        assert_eq!(
            outcome,
            ToolOutcome::Result(json!({"path": "note.md", "bytes": 5}))
        );
        assert_eq!(
            std::fs::read_to_string(host.workspace().root().join("note.md")).expect("file"),
            "hello"
        );
    }

    #[tokio::test]
    async fn a_refusal_is_an_error_outcome_with_the_python_message() {
        let (_dir, host) = host();
        let policy = ToolPolicy::default();
        let scope = CallScope::default();
        let arguments = args(json!({"path": "../escape.md", "content": "x"}));
        assert_eq!(
            host.execute(call("write_file", &arguments, &policy, &scope))
                .await,
            ToolOutcome::Error("Path escapes the agent workspace.".into())
        );
    }

    #[tokio::test]
    async fn the_role_check_runs_before_the_tool_does() {
        let (dir, host) = host();
        let restricted = NativeTools::new(
            host.workspace().clone(),
            ToolConfig {
                role: "user".into(),
                ..host.config().clone()
            },
            WorkerClient::new("http://127.0.0.1:1"),
        );
        let exec = ToolPolicy {
            risk: "exec".into(),
            ..ToolPolicy::default()
        };
        let scope = CallScope::default();
        let arguments = args(json!({"command": "ls"}));
        assert_eq!(
            restricted
                .execute(call("run_command", &arguments, &exec, &scope))
                .await,
            ToolOutcome::Error("'run_command' 툴은 관리자 전용입니다.".into())
        );
        drop(dir);
    }

    #[derive(Debug, Default)]
    struct RecordingHooks {
        events: Mutex<Vec<String>>,
        block: Mutex<Option<String>>,
        unrecorded: Mutex<Option<String>>,
    }

    impl HookSink for RecordingHooks {
        fn pre_tool(
            &self,
            tool: &str,
            arg_keys: &[String],
            _scope: &CallScope,
        ) -> Result<(), String> {
            let mut arg_keys = arg_keys.to_vec();
            arg_keys.sort();
            self.events
                .lock()
                .expect("lock")
                .push(format!("pre:{tool}:{}", arg_keys.join(",")));
            match self.block.lock().expect("lock").clone() {
                Some(reason) => Err(reason),
                None => Ok(()),
            }
        }

        fn record_before(
            &self,
            _run: &RunProof,
            claim: &StepClaim,
            _scope: &CallScope,
        ) -> Result<(), String> {
            self.events
                .lock()
                .expect("lock")
                .push(format!("record:{}:{}", claim.tool, claim.tier));
            match self.unrecorded.lock().expect("lock").clone() {
                Some(reason) => Err(reason),
                None => Ok(()),
            }
        }

        fn record_after(
            &self,
            _run: &RunProof,
            _end: &StepEnd,
            _scope: &CallScope,
        ) -> Result<(), String> {
            Ok(())
        }

        fn post_tool(&self, tool: &str, status: &str, detail: &str, _scope: &CallScope) {
            self.events
                .lock()
                .expect("lock")
                .push(format!("post:{tool}:{status}:{detail}"));
        }
    }

    #[tokio::test]
    async fn a_wired_hook_sink_sees_both_ends_and_can_block() {
        let (_dir, host) = host();
        let hooks = Arc::new(RecordingHooks::default());
        let host = host.clone().with_hooks(hooks.clone());
        let policy = ToolPolicy::default();
        let scope = CallScope::default();

        let ok = args(json!({"path": "a.md", "content": "x"}));
        host.execute(call("write_file", &ok, &policy, &scope)).await;
        let bad = args(json!({"path": "../out", "content": "x"}));
        host.execute(call("write_file", &bad, &policy, &scope))
            .await;
        assert_eq!(
            hooks.events.lock().expect("lock").clone(),
            vec![
                "pre:write_file:content,path".to_string(),
                "record:write_file:A3".to_string(),
                "post:write_file:ok:".to_string(),
                "pre:write_file:content,path".to_string(),
                "record:write_file:A3".to_string(),
                "post:write_file:error:Path escapes the agent workspace.".to_string(),
            ],
            "post_tool fires on the error path too"
        );

        *hooks.unrecorded.lock().expect("lock") = Some("the audit queue is full".into());
        let unrecorded = args(json!({"path": "unrecorded.md", "content": "x"}));
        assert_eq!(
            host.execute(call("write_file", &unrecorded, &policy, &scope))
                .await,
            ToolOutcome::Error("'write_file' was not run: the audit queue is full".into())
        );
        assert!(!host.workspace().root().join("unrecorded.md").exists());

        *hooks.block.lock().expect("lock") = Some("blocked by policy".into());
        assert_eq!(
            host.execute(call("write_file", &ok, &policy, &scope)).await,
            ToolOutcome::Error("blocked by policy".into())
        );
        assert!(
            !host.workspace().root().join("blocked.md").exists(),
            "a blocked pre_tool hook stops the write"
        );
    }

    #[tokio::test]
    async fn an_unknown_tool_never_pretends_to_have_run() {
        let (_dir, host) = host();
        let policy = ToolPolicy::default();
        let scope = CallScope::default();
        assert!(!host.handles("vision_analyze"));
        assert_eq!(
            host.execute(call("vision_analyze", &Map::new(), &policy, &scope))
                .await,
            ToolOutcome::Error("Unknown tool: vision_analyze".into())
        );
        assert!(
            !host.handles("read_file"),
            "the default config keeps legacy routing"
        );
        let enabled = NativeTools::new(
            host.workspace().clone(),
            host.config().clone().with_native_readonly(true),
            WorkerClient::new("http://127.0.0.1:1"),
        );
        assert!(enabled.handles("read_file"));
    }

    #[test]
    fn the_config_defaults_are_pythons_defaults() {
        let config = ToolConfig::from_env();
        assert_eq!(config.role, "user");
        assert_eq!(
            config.native_readonly,
            std::env::var(NATIVE_READONLY_ENV).is_err()
        );
        assert!(!ToolConfig::default().native_readonly);
        assert_eq!(
            config.blocked_write_prefixes,
            crate::kernel::policy::default_blocked_write_prefixes()
        );
        assert!(config.brain_dir.ends_with(".ltcai-brain") || config.brain_dir.is_absolute());
        let configured = ToolConfig::default()
            .with_role(Some("owner".into()))
            .with_blocked_write_prefixes(vec!["/srv/".into()]);
        assert_eq!(configured.role, "owner");
        assert_eq!(configured.blocked_write_prefixes, vec!["/srv/".to_string()]);
        assert_eq!(
            ToolConfig::default().with_role(None).role,
            "user",
            "an absent role keeps the safe default"
        );
    }

    #[test]
    fn web_and_inspect_tools_are_sorted_and_native() {
        assert_eq!(WEB_AND_INSPECT_TOOLS.len(), 3);
        let mut sorted = WEB_AND_INSPECT_TOOLS.to_vec();
        sorted.sort_unstable();
        assert_eq!(WEB_AND_INSPECT_TOOLS.to_vec(), sorted);
        for tool in WEB_AND_INSPECT_TOOLS {
            assert!(is_native(tool), "{tool} must be dispatched natively");
        }
    }

    #[tokio::test]
    async fn launch_requires_explicit_approval_policy() {
        let (_dir, tools) = host();
        for name in ["computer_open_app", "computer_open_url"] {
            let policy = ToolPolicy {
                auto_approve: true,
                ..Default::default()
            };
            let error = tools
                .run(call(name, &Map::new(), &policy, &CallScope::default()))
                .await
                .unwrap_err();
            assert!(error.message.contains("approval"));
        }
    }
}
