use lattice_text::legacy::decode_text;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::fs_read::children;
use super::str_arg;
use crate::tools::formats::DocumentFormats;
use crate::tools::local::{expanduser, LOCAL_MAX_FILE_BYTES};
use crate::tools::safe_io::safe_read_bytes;
use crate::tools::sandbox::{resolve_soft, ToolError, Workspace};

const NATIVE_TEXT: [&str; 5] = ["csv", "htm", "html", "md", "txt"];
const WORKER_FORMATS: [&str; 4] = ["docx", "pdf", "pptx", "xlsx"];
pub const DOCUMENT_MAX_READ_BYTES: u64 = 20_000_000;

fn locate(workspace: &Workspace, raw: &str) -> Result<PathBuf, ToolError> {
    if workspace.is_confined() {
        return workspace.resolve(raw);
    }
    let expanded = expanduser(raw);
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir().unwrap_or_default().join(expanded)
    };
    Ok(resolve_soft(&absolute))
}

fn read_bytes(workspace: &Workspace, path: &Path, limit: u64) -> Result<Vec<u8>, ToolError> {
    if workspace.is_confined() {
        return safe_read_bytes(workspace, path, limit);
    }
    let size = std::fs::metadata(path)
        .map_err(|e| ToolError::tool(e.to_string()))?
        .len();
    if size > limit {
        return Err(ToolError::tool(format!(
            "파일이 너무 큽니다 ({size} bytes). 최대 {limit} bytes."
        )));
    }
    std::fs::read(path).map_err(|e| ToolError::tool(format!("파일 읽기 실패: {e}")))
}

pub fn read_document(
    workspace: &Workspace,
    formats: Option<&dyn DocumentFormats>,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let raw = str_arg(args, "path", "");
    let target = locate(workspace, &raw)?;
    if !target.exists() {
        return Err(ToolError::tool(format!("파일이 없습니다: {raw}")));
    }
    if !target.is_file() {
        return Err(ToolError::tool(format!("파일이 아닙니다: {raw}")));
    }
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !NATIVE_TEXT.contains(&ext.as_str()) {
        if let Some(formats) = formats {
            let bytes = read_bytes(workspace, &target, DOCUMENT_MAX_READ_BYTES)?;
            if let Some(read) = formats.read(&raw, &bytes) {
                let mut fields = read.map_err(ToolError::tool)?;
                fields.insert("path".into(), json!(target.display().to_string()));
                fields.insert("ext".into(), json!(format!(".{ext}")));
                fields.insert("reader".into(), json!("native"));
                return Ok(Value::Object(fields));
            }
        }
    }
    if WORKER_FORMATS.contains(&ext.as_str()) {
        return Ok(Value::Null);
    }
    if !NATIVE_TEXT.contains(&ext.as_str()) {
        return Err(ToolError::tool(format!("지원하지 않는 형식입니다: .{ext}")));
    }
    let bytes = read_bytes(workspace, &target, DOCUMENT_MAX_READ_BYTES)?;
    let decoded = decode_text(&bytes).text.into_owned();
    let is_page = matches!(ext.as_str(), "html" | "htm");
    let text = if is_page {
        crate::tools::web::distill_html_to_text(&decoded, "").text
    } else {
        decoded
    };
    let mut answer = json!({
        "path": target.display().to_string(),
        "ext": format!(".{ext}"),
        "text": text,
        "chars": text.chars().count(),
        "reader": "native",
    });
    let page = formats
        .filter(|_| is_page)
        .and_then(|formats| formats.read(&raw, &bytes))
        .and_then(Result::ok);
    if let Some(tables) = page.and_then(|mut fields| fields.remove("merged_tables")) {
        answer["merged_tables"] = tables;
    }
    Ok(answer)
}

pub fn local_list(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let raw = str_arg(args, "path", "");
    let target = locate(workspace, &raw)?;
    if !target.exists() {
        return Err(ToolError::tool(format!("경로가 존재하지 않습니다: {raw}")));
    }
    if !target.is_dir() {
        return Err(ToolError::tool(format!("폴더가 아닙니다: {raw}")));
    }
    let items: Vec<Value> = children(&target)?
        .iter()
        .map(|e| {
            let kind = if e.is_symlink { "symlink" } else if e.is_dir { "directory" } else { "file" };
            json!({
                "name": e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "path": e.path.display().to_string(),
                "type": kind,
                "size": e.size,
            })
        })
        .collect();
    Ok(json!({"path": target.display().to_string(), "items": items}))
}

pub fn local_read(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let raw = str_arg(args, "path", "");
    let target = locate(workspace, &raw)?;
    if !target.exists() {
        return Err(ToolError::tool(format!("파일이 존재하지 않습니다: {raw}")));
    }
    if !target.is_file() {
        return Err(ToolError::tool(format!("파일이 아닙니다: {raw}")));
    }
    let bytes = read_bytes(workspace, &target, LOCAL_MAX_FILE_BYTES)?;
    Ok(json!({
        "path": target.display().to_string(),
        "size": bytes.len(),
        "content": decode_text(&bytes).text,
    }))
}
