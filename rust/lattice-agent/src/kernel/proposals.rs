use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::kernel::governor::{classify_tool_call, Classification, CHANGE_ADDITIVE};
use crate::kernel::policy::ToolPolicy;
use crate::tools::formats::{DocumentFormats, TextEdit};
use crate::tools::native_readonly::DOCUMENT_MAX_READ_BYTES;
use crate::tools::safe_io::safe_read_bytes;
use crate::tools::sandbox::Workspace;
use lattice_base::pystr::{is_truthy, py_str};
use lattice_text::pydiff::{splitlines, unified_diff};

use lattice_auth::governance::proposals::{
    NewReviewItem, ProposalStore, MAX_DIFF_LINES, MAX_STAGED_BYTES, SMALL_TIER_DIFF_LINES,
};

pub const GOVERNED_TOOLS: [&str; 2] = ["edit_file", "write_file"];

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Silent,
    AllowAdditive(Classification),
    Proposed {
        classification: Classification,
        proposal: Value,
    },
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
pub struct Governor<'a> {
    pub workspace: &'a Workspace,
    pub store: &'a dyn ProposalStore,
    pub user_email: Option<&'a str>,
    pub workspace_id: Option<&'a str>,
    pub conversation_id: Option<&'a str>,
    pub formats: Option<&'a dyn DocumentFormats>,
}

impl Governor<'_> {
    pub fn review(&self, name: &str, args: &Map<String, Value>, policy: &ToolPolicy) -> Verdict {
        if !crate::kernel::policy::in_set(&GOVERNED_TOOLS, name) {
            return Verdict::Silent;
        }
        let exists = |candidate: &str| self.path_is_file(candidate);
        let classification = classify_tool_call(name, args, policy, &exists);
        if classification.change_class == CHANGE_ADDITIVE {
            return Verdict::AllowAdditive(classification);
        }
        if !classification.proposal_required {
            return Verdict::Silent;
        }
        let path = str_arg(args, "path");
        if let Some(formats) = self.formats.filter(|formats| formats.is_staged(&path)) {
            return match self.propose_document_edit(name, args, formats, &classification, policy) {
                Ok(proposal) => Verdict::Proposed {
                    classification,
                    proposal,
                },
                Err(error) => Verdict::Failed(error),
            };
        }
        let before = match self.snapshot(&path) {
            Ok(before) => before,
            Err(error) => return Verdict::Failed(error),
        };
        let after = match staged_content(name, args, &before.1) {
            Ok(Some(content)) => content,
            Ok(None) => return Verdict::Silent,
            Err(error) => return Verdict::Failed(error),
        };
        match self.stage_update(&path, before, &after, &classification, policy) {
            Ok(proposal) => Verdict::Proposed {
                classification,
                proposal,
            },
            Err(error) => Verdict::Failed(error),
        }
    }

    fn propose_document_edit(
        &self,
        name: &str,
        args: &Map<String, Value>,
        formats: &dyn DocumentFormats,
        classification: &Classification,
        policy: &ToolPolicy,
    ) -> Result<Value, String> {
        let path = str_arg(args, "path");
        if name != "edit_file" {
            return Err(format!(
                "{path} is not a text file. Change it with edit_file and the exact text to replace"
            ));
        }
        let target = self
            .workspace
            .resolve(&path)
            .map_err(|error| error.message)?;
        let bytes = safe_read_bytes(self.workspace, &target, DOCUMENT_MAX_READ_BYTES)
            .map_err(|error| error.message)?;
        let (old, new) = (str_arg(args, "old_string"), str_arg(args, "new_string"));
        let staged = formats.stage(
            &bytes,
            TextEdit {
                path: &path,
                old: &old,
                new: &new,
                all: args.get("replace_all").is_some_and(is_truthy),
            },
        )?;
        let mut payload = staged.payload;
        let tier = tier(staged.diff.len());
        payload.insert("path".into(), json!(path));
        payload.insert("diff".into(), json!(staged.diff));
        payload.insert("tier".into(), json!(tier));
        payload.insert("before_bytes".into(), json!(bytes.len()));
        self.create(
            &path,
            staged.kind,
            Value::Object(payload),
            classification,
            policy,
        )
    }

    fn create(
        &self,
        path: &str,
        kind: &str,
        payload: Value,
        classification: &Classification,
        policy: &ToolPolicy,
    ) -> Result<Value, String> {
        let mut provenance = Map::new();
        provenance.insert("proposed_by".into(), json!("agent"));
        provenance.insert("reason".into(), json!(classification.reason));
        provenance.insert("tool".into(), json!(classification.tool));
        provenance.insert("change_class".into(), json!(classification.change_class));
        if !policy.risk.is_empty() {
            provenance.insert("risk".into(), json!(policy.risk));
        }
        if let Some(conversation_id) = self.conversation_id {
            provenance.insert("conversation_id".into(), json!(conversation_id));
        }
        provenance.insert(
            "workspace_sha256".into(),
            json!(sha256_text(&self.workspace.root().to_string_lossy())),
        );
        provenance.insert("source_detail".into(), json!("agent change governor"));
        self.store.create(&NewReviewItem {
            title: format!("파일 수정 제안: {path}"),
            summary: if classification.reason.is_empty() {
                "기존 파일을 변경하는 작업이라 검토 후 적용됩니다.".into()
            } else {
                classification.reason.clone()
            },
            source: "change_proposal".into(),
            kind: kind.into(),
            payload,
            provenance: Value::Object(provenance),
            user_email: self.user_email.map(str::to_string),
            workspace_id: self.workspace_id.map(str::to_string),
        })
    }

    pub fn propose_file_update(
        &self,
        path: &str,
        new_content: &str,
        classification: &Classification,
        policy: &ToolPolicy,
    ) -> Result<Value, String> {
        self.stage_update(
            path,
            self.snapshot(path)?,
            new_content,
            classification,
            policy,
        )
    }

    fn stage_update(
        &self,
        path: &str,
        (base_exists, before): (bool, String),
        new_content: &str,
        classification: &Classification,
        policy: &ToolPolicy,
    ) -> Result<Value, String> {
        check_size(new_content.len())?;
        let mut diff = unified_diff(
            &splitlines(&before),
            &splitlines(new_content),
            &format!("a/{path}"),
            &format!("b/{path}"),
            3,
        );
        diff.truncate(MAX_DIFF_LINES);
        let tier = tier(diff.len());
        let payload = json!({
            "path": path,
            "diff": diff,
            "new_content": new_content,
            "tier": tier,
            "before_bytes": before.len(),
            "after_bytes": new_content.len(),
            "base_exists": base_exists,
            "base_sha256": if base_exists { sha256_text(&before) } else { String::new() },
        });
        self.create(path, "file_update", payload, classification, policy)
    }

    fn path_is_file(&self, path: &str) -> bool {
        self.workspace
            .resolve(path)
            .map(|target| target.is_file())
            .unwrap_or(false)
    }

    pub fn snapshot(&self, path: &str) -> Result<(bool, String), String> {
        let target = self.workspace.resolve(path).map_err(|err| err.message)?;
        match std::fs::metadata(&target) {
            Ok(meta) => check_size(usize::try_from(meta.len()).unwrap_or(usize::MAX))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((false, String::new()))
            }
            Err(err) => return Err(err.to_string()),
        }
        let bytes = safe_read_bytes(self.workspace, &target, MAX_STAGED_BYTES as u64)
            .map_err(|err| err.message)?;
        check_size(bytes.len())?;
        String::from_utf8(bytes)
            .map(|text| (true, text))
            .map_err(|_| format!("{path} is not UTF-8"))
    }
}

fn check_size(bytes: usize) -> Result<(), String> {
    if bytes > MAX_STAGED_BYTES {
        return Err(format!(
            "Cannot stage {bytes} bytes. The limit is {MAX_STAGED_BYTES} bytes."
        ));
    }
    Ok(())
}

fn staged_content(
    name: &str,
    args: &Map<String, Value>,
    before: &str,
) -> Result<Option<String>, String> {
    if name == "write_file" {
        return Ok(Some(str_arg(args, "content")));
    }
    let old = str_arg(args, "old_string");
    let new = str_arg(args, "new_string");
    if old.is_empty() {
        return Ok(None);
    }
    let count = before.matches(&old).count();
    if count == 0 || (count != 1 && !args.get("replace_all").is_some_and(is_truthy)) {
        return Ok(None);
    }
    check_size((before.len() - old.len() * count).saturating_add(new.len().saturating_mul(count)))?;
    Ok(Some(before.replace(&old, &new)))
}

fn tier(diff_lines: usize) -> &'static str {
    if diff_lines <= SMALL_TIER_DIFF_LINES {
        "small"
    } else {
        "large"
    }
}

fn str_arg(args: &Map<String, Value>, key: &str) -> String {
    match args.get(key) {
        Some(value) if is_truthy(value) => py_str(value),
        _ => String::new(),
    }
}

pub fn sha256_text(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
#[path = "proposals_tests.rs"]
mod tests;
