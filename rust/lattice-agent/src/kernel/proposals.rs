use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::kernel::governor::{classify_tool_call, Classification, CHANGE_ADDITIVE};
use crate::kernel::policy::ToolPolicy;
use crate::tools::formats::{DocumentFormats, TextEdit};
use crate::tools::native_readonly::DOCUMENT_MAX_READ_BYTES;
use crate::tools::safe_io::safe_read_bytes;
use crate::tools::sandbox::Workspace;
use lattice_base::pystr::{char_slice, is_truthy, py_str};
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
        let Some(after) = self.staged_content(name, args) else {
            return Verdict::Silent;
        };
        match self.propose_file_update(&path, &after, &classification, policy) {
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
        let (base_exists, before) = self.snapshot(path);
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
            "new_content": char_slice(new_content, MAX_STAGED_BYTES),
            "tier": tier,
            "before_bytes": before.len(),
            "after_bytes": new_content.len(),
            "base_exists": base_exists,
            "base_sha256": if base_exists { sha256_text(&before) } else { String::new() },
        });
        self.create(path, "file_update", payload, classification, policy)
    }

    fn staged_content(&self, name: &str, args: &Map<String, Value>) -> Option<String> {
        match name {
            "write_file" => {
                Some(char_slice(&str_arg(args, "content"), MAX_STAGED_BYTES).to_string())
            }
            "edit_file" => {
                let before = self.snapshot(&str_arg(args, "path")).1;
                let old = str_arg(args, "old_string");
                let new = str_arg(args, "new_string");
                if old.is_empty() || !before.contains(&old) {
                    return None;
                }
                if args.get("replace_all").is_some_and(is_truthy) {
                    return Some(
                        char_slice(&before.replace(&old, &new), MAX_STAGED_BYTES).to_string(),
                    );
                }
                if before.matches(&old).count() != 1 {
                    return None;
                }
                Some(char_slice(&before.replacen(&old, &new, 1), MAX_STAGED_BYTES).to_string())
            }
            _ => None,
        }
    }

    fn path_is_file(&self, path: &str) -> bool {
        self.workspace
            .resolve(path)
            .map(|target| target.is_file())
            .unwrap_or(false)
    }

    pub fn snapshot(&self, path: &str) -> (bool, String) {
        let Ok(target) = self.workspace.resolve(path) else {
            return (false, String::new());
        };
        if !target.is_file() {
            return (false, String::new());
        }
        match std::fs::read(&target) {
            Ok(bytes) => {
                let clipped = if bytes.len() > MAX_STAGED_BYTES {
                    &bytes[..MAX_STAGED_BYTES]
                } else {
                    &bytes[..]
                };
                (true, String::from_utf8_lossy(clipped).into_owned())
            }
            Err(_) => (false, String::new()),
        }
    }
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
