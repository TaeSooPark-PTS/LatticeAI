use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::tools::args;
use crate::tools::files::io_error;
use crate::tools::journal::RunJournal;
use crate::tools::sandbox::{ToolError, MAX_FILE_BYTES};
use lattice_base::pystr::{char_slice, is_truthy, py_str};

pub const KNOWLEDGE_FOLDERS: [&str; 5] =
    ["00_Raw", "10_Wiki", "20_Skills", "30_Projects", "40_Log"];

pub fn default_brain_dir() -> PathBuf {
    for name in ["LATTICEAI_OBSIDIAN_VAULT_DIR", "LATTICEAI_BRAIN_DIR"] {
        if let Some(value) = std::env::var_os(name) {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join(".ltcai-brain")
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn scope_digest(kind: &str, value: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update([0u8]);
    hasher.update(value.as_bytes());
    let hex = hex_lower(&hasher.finalize());
    format!("{kind}-{}", &hex[..24])
}

fn scope_of(args: &Map<String, Value>) -> Result<(String, String), ToolError> {
    let workspace_id = args::coerced_str(args, "workspace_id", "")
        .trim()
        .to_string();
    let user_email = args::coerced_str(args, "user_email", "")
        .trim()
        .to_lowercase();
    if workspace_id.is_empty() || user_email.is_empty() {
        return Err(ToolError::tool(
            "Knowledge tool execution requires an authenticated workspace and user scope.",
        ));
    }
    Ok((workspace_id, user_email))
}

pub fn scope_root(brain_dir: &Path, workspace_id: &str, user_email: &str) -> PathBuf {
    brain_dir
        .join(".lattice-scopes")
        .join(scope_digest("workspace", workspace_id))
        .join(scope_digest("user", user_email))
}

fn safe_folder(args: &Map<String, Value>) -> Result<String, ToolError> {
    let folder = match args.get("folder") {
        None => "00_Raw".to_string(),
        Some(value) => py_str(value),
    };
    if KNOWLEDGE_FOLDERS.contains(&folder.as_str()) {
        Ok(folder)
    } else {
        Err(ToolError::tool(format!(
            "Unknown knowledge folder: {folder}"
        )))
    }
}

fn safe_title(title: Option<&str>, content: &str) -> Result<String, ToolError> {
    let base = match title {
        Some(title) if !title.is_empty() => title.to_string(),
        _ => {
            let stripped = content.trim();
            let Some(first) = stripped.lines().next() else {
                return Err(ToolError::tool("list index out of range"));
            };
            let first = char_slice(first, 60);
            if first.is_empty() {
                "note".to_string()
            } else {
                first.to_string()
            }
        }
    };
    let filtered: String = base
        .chars()
        .filter(|character| character.is_alphanumeric() || matches!(character, ' ' | '-' | '_'))
        .collect();
    let joined = filtered.split_whitespace().collect::<Vec<_>>().join("_");
    Ok(if joined.is_empty() {
        "note".to_string()
    } else {
        joined
    })
}

pub fn knowledge_save(brain_dir: &Path, args: &Map<String, Value>) -> Result<Value, ToolError> {
    knowledge_save_journaled(None, brain_dir, args)
}

/// Saves a note through the journal of the run, when there is one.
pub fn knowledge_save_journaled(
    journal: Option<Arc<dyn RunJournal>>,
    brain_dir: &Path,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let (result, _) = save_note(journal, brain_dir, args)?;
    Ok(result)
}

pub fn obsidian_save(brain_dir: &Path, args: &Map<String, Value>) -> Result<Value, ToolError> {
    obsidian_save_journaled(None, brain_dir, args)
}

/// Saves a vault note through the journal of the run, when there is one.
pub fn obsidian_save_journaled(
    journal: Option<Arc<dyn RunJournal>>,
    brain_dir: &Path,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let (mut result, root) = save_note(journal, brain_dir, args)?;
    result["vault_root"] = json!(root.display().to_string());
    result["obsidian_uri_hint"] = json!(format!(
        "obsidian://open?path={}",
        result["path"].as_str().unwrap_or_default()
    ));
    Ok(result)
}

fn save_note(
    journal: Option<Arc<dyn RunJournal>>,
    brain_dir: &Path,
    args: &Map<String, Value>,
) -> Result<(Value, PathBuf), ToolError> {
    let content = args::required_str(args, "content")?;
    let (workspace_id, user_email) = scope_of(args)?;
    let folder = safe_folder(args)?;
    if content.is_empty() {
        return Err(ToolError::tool("Knowledge content is required."));
    }
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(ToolError::tool("Knowledge content is too large."));
    }

    let root = scope_root(brain_dir, &workspace_id, &user_email);
    let scoped_ws = crate::tools::sandbox::Workspace::new(&root)
        .map_err(io_error)?
        .with_journal(journal);

    let title = args
        .get("title")
        .filter(|value| is_truthy(value))
        .map(py_str);
    let stem = safe_title(title.as_deref(), &content)?;
    let mut counter = 1usize;
    let filename = loop {
        let filename = if counter == 1 {
            format!("{stem}.md")
        } else {
            format!("{stem}_{counter}.md")
        };
        let rel = format!("{folder}/{filename}");
        let candidate = scoped_ws.resolve(&rel)?;
        if crate::tools::safe_io::safe_create_new_bytes(&scoped_ws, &candidate, content.as_bytes())?
        {
            break filename;
        }
        counter += 1;
    };
    let display_target = root.join(&folder).join(&filename);

    Ok((
        json!({
            "folder": folder,
            "filename": filename,
            "path": display_target.display().to_string(),
        }),
        root,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        let mut map = value.as_object().expect("object").clone();
        map.entry("workspace_id".to_string())
            .or_insert(json!("personal"));
        map.entry("user_email".to_string())
            .or_insert(json!("Owner@Example.com"));
        map
    }

    #[test]
    fn a_note_lands_in_its_scoped_folder_and_names_itself_from_the_first_line() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = knowledge_save(
            dir.path(),
            &args(json!({"content": "회의 메모: 첫 줄\n\n본문"})),
        )
        .expect("save");
        assert_eq!(result["folder"], "00_Raw");
        assert_eq!(result["filename"], "회의_메모_첫_줄.md");
        let path = result["path"].as_str().expect("path");
        let scoped = scope_root(dir.path(), "personal", "owner@example.com");
        assert_eq!(
            Path::new(path),
            scoped.join("00_Raw").join("회의_메모_첫_줄.md")
        );
        assert_eq!(
            std::fs::read_to_string(path).expect("read"),
            "회의 메모: 첫 줄\n\n본문"
        );
    }

    #[test]
    fn the_scope_partition_is_the_python_digest() {
        assert_eq!(
            scope_digest("workspace", "personal"),
            format!("workspace-{}", &sha256_hex("workspace\0personal")[..24])
        );
        let root = scope_root(Path::new("/brain"), "personal", "owner@example.com");
        assert_eq!(
            root,
            Path::new("/brain")
                .join(".lattice-scopes")
                .join(scope_digest("workspace", "personal"))
                .join(scope_digest("user", "owner@example.com"))
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let first = knowledge_save(dir.path(), &args(json!({"content": "a"}))).expect("a");
        let mut upper = args(json!({"content": "b"}));
        upper.insert("user_email".into(), json!("OWNER@EXAMPLE.COM"));
        let second = knowledge_save(dir.path(), &upper).expect("b");
        let parent = |value: &Value| {
            PathBuf::from(value["path"].as_str().expect("path"))
                .parent()
                .expect("parent")
                .to_path_buf()
        };
        assert_eq!(parent(&first), parent(&second));
    }

    fn sha256_hex(text: &str) -> String {
        use sha2::{Digest, Sha256};
        hex_lower(&Sha256::digest(text.as_bytes()))
    }

    #[test]
    fn a_repeated_title_gets_a_counter_rather_than_an_overwrite() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = knowledge_save(
            dir.path(),
            &args(json!({"content": "note", "title": "일지"})),
        )
        .expect("first");
        let second = knowledge_save(
            dir.path(),
            &args(json!({"content": "other", "title": "일지"})),
        )
        .expect("second");
        assert_eq!(first["filename"], "일지.md");
        assert_eq!(second["filename"], "일지_2.md");
        assert_eq!(
            std::fs::read_to_string(first["path"].as_str().expect("path")).expect("read"),
            "note",
            "the first note is untouched"
        );
    }

    #[test]
    fn obsidian_save_adds_the_vault_root_and_the_uri_hint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result =
            obsidian_save(dir.path(), &args(json!({"content": "x", "title": "n"}))).expect("save");
        let path = result["path"].as_str().expect("path");
        assert_eq!(
            result["obsidian_uri_hint"],
            json!(format!("obsidian://open?path={path}"))
        );
        assert!(path.starts_with(result["vault_root"].as_str().expect("root")));
    }

    #[test]
    fn the_refusals_are_the_python_messages() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            knowledge_save(dir.path(), &args(json!({})))
                .expect_err("missing")
                .message,
            "'content'"
        );
        assert_eq!(
            knowledge_save(dir.path(), &args(json!({"content": ""})))
                .expect_err("empty")
                .message,
            "Knowledge content is required."
        );
        assert_eq!(
            knowledge_save(
                dir.path(),
                &args(json!({"content": "x", "folder": "99_Nope"}))
            )
            .expect_err("folder")
            .message,
            "Unknown knowledge folder: 99_Nope"
        );
        assert_eq!(
            knowledge_save(dir.path(), &args(json!({"content": "x", "folder": null})))
                .expect_err("folder")
                .message,
            "Unknown knowledge folder: None"
        );
        let big = "x".repeat(MAX_FILE_BYTES as usize + 1);
        assert_eq!(
            knowledge_save(dir.path(), &args(json!({"content": big})))
                .expect_err("too large")
                .message,
            "Knowledge content is too large."
        );
    }

    #[test]
    fn an_unscoped_call_fails_closed_instead_of_using_the_shared_vault() {
        let dir = tempfile::tempdir().expect("tempdir");
        for scope in [
            json!({"content": "x"}),
            json!({"content": "x", "workspace_id": "personal"}),
            json!({"content": "x", "user_email": "a@b.c"}),
            json!({"content": "x", "workspace_id": "  ", "user_email": "a@b.c"}),
        ] {
            let map = scope.as_object().expect("object").clone();
            assert_eq!(
                knowledge_save(dir.path(), &map)
                    .expect_err("unscoped")
                    .message,
                "Knowledge tool execution requires an authenticated workspace and user scope."
            );
        }
    }

    #[test]
    fn a_title_of_only_punctuation_falls_back_to_note() {
        assert_eq!(safe_title(Some("???"), "body").expect("title"), "note");
        assert_eq!(
            safe_title(None, "  \n  ").expect_err("empty").message,
            "list index out of range"
        );
        assert_eq!(
            safe_title(None, &format!("{}\nrest", "가".repeat(80))).expect("title"),
            "가".repeat(60),
            "the derived title is capped at 60 characters, not bytes"
        );
        assert_eq!(safe_title(Some("a  b"), "").expect("title"), "a_b");
    }

    #[test]
    fn the_folder_set_is_the_python_structure() {
        assert_eq!(KNOWLEDGE_FOLDERS.len(), 5);
        for folder in ["00_Raw", "10_Wiki", "20_Skills", "30_Projects", "40_Log"] {
            assert!(KNOWLEDGE_FOLDERS.contains(&folder), "{folder}");
        }
    }
}
