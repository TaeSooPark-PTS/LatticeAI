use std::collections::BTreeSet;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use crate::toolsurface::mcp::{detail, json_text, require_user};

use super::gov::{
    default_gov, gov_named, permission_for, DESCRIPTIONS, HANDLERS, TOOL_CATALOG_BRIEF,
};
use super::{tool_err, tool_ok, ToolsState};

pub(crate) async fn permissions(State(state): State<ToolsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let mut names: Vec<&str> = gov_named_keys();
    names.sort_unstable();
    let items: Vec<String> = names
        .into_iter()
        .map(|n| serde_json::to_string(&permission_for(n)).unwrap_or_else(|_| "{}".into()))
        .collect();
    json_text(
        StatusCode::OK,
        &format!(
            "{{\"status\":\"ok\",\"permissions\":[{}]}}",
            items.join(",")
        ),
    )
}

fn gov_named_keys() -> Vec<&'static str> {
    vec![
        "list_dir",
        "workspace_tree",
        "read_file",
        "search_files",
        "grep",
        "inspect_html",
        "preview_url",
        "todo_read",
        "local_list",
        "local_read",
        "read_document",
        "git_status",
        "git_diff",
        "git_log",
        "git_show",
        "code_usages",
        "code_impact",
        "knowledge_search",
        "knowledge_tree",
        "obsidian_search",
        "obsidian_tree",
        "computer_screenshot",
        "computer_status",
        "chrome_status",
        "computer_use_status",
        "network_status",
        "write_file",
        "edit_file",
        "create_web_project",
        "create_docx",
        "create_xlsx",
        "create_pptx",
        "create_pdf",
        "todo_write",
        "knowledge_save",
        "obsidian_save",
        "local_write",
        "run_command",
        "build_project",
        "deploy_project",
        "computer_click",
        "computer_type",
        "computer_key",
        "computer_scroll",
        "computer_drag",
        "computer_move",
        "computer_open_app",
        "computer_open_url",
        "vision_analyze",
        "web_fetch",
        "web_search",
        "computer_ui_inspect",
    ]
}

pub(crate) async fn registry(State(state): State<ToolsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let diag = diagnostics_value();
    let mut names: BTreeSet<&str> = HANDLERS.iter().copied().collect();
    names.extend(gov_named_keys());
    names.extend(DESCRIPTIONS.iter().map(|(n, _)| *n));
    let mut tools = Vec::new();
    for name in names {
        let g = gov_named(name).unwrap_or_else(default_gov);
        let policy = g.to_map();
        let perm = permission_for(name);
        let desc = DESCRIPTIONS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, d)| *d)
            .unwrap_or("");
        let mut tool = OrderedMap::new();
        tool.insert("name", json!(name));
        tool.insert("registered", json!(HANDLERS.contains(&name)));
        tool.insert("governed", json!(gov_named(name).is_some()));
        tool.insert(
            "described",
            json!(DESCRIPTIONS.iter().any(|(n, _)| *n == name)),
        );
        tool.insert("description", json!(desc));
        tool.insert("policy", serde_json::to_value(&policy).unwrap_or(json!({})));
        tool.insert(
            "permission",
            serde_json::to_value(&perm).unwrap_or(json!({})),
        );
        tools.push(serde_json::to_string(&tool).unwrap_or_else(|_| "{}".into()));
    }
    let status = if diag.ready { "ok" } else { "degraded" };
    let text = format!(
        "{{\"schema_version\":\"tool-registry-contract/v1\",\"status\":\"{status}\",\"boundary\":{{\"owner\":\"latticeai.core.tool_registry.ToolRegistry\",\"dispatch_owner\":\"latticeai.tools.DEFAULT_TOOL_REGISTRY\",\"policy_owner\":\"latticeai.core.tool_registry.ToolRegistry\",\"permission_owner\":\"latticeai.services.tool_dispatch.ToolDispatchService\"}},\"catalog_brief\":{},\"diagnostics\":{},\"tools\":[{}]}}",
        serde_json::to_string(TOOL_CATALOG_BRIEF.trim()).unwrap_or_else(|_| "\"\"".into()),
        serde_json::to_string(&diag.to_value()).unwrap_or_else(|_| "{}".into()),
        tools.join(","),
    );
    json_text(StatusCode::OK, &text)
}

struct Diag {
    ready: bool,
    registered: usize,
    governed: usize,
    described: usize,
    gov_without: Vec<String>,
    handler_without_gov: Vec<String>,
    handler_without_desc: Vec<String>,
    desc_without: Vec<String>,
}

impl Diag {
    fn to_value(&self) -> OrderedMap {
        let mut m = OrderedMap::new();
        m.insert("ready", json!(self.ready));
        m.insert("registered_tools", json!(self.registered));
        m.insert("governed_tools", json!(self.governed));
        m.insert("described_tools", json!(self.described));
        m.insert("governance_without_handler", json!(self.gov_without));
        m.insert(
            "handler_without_governance",
            json!(self.handler_without_gov),
        );
        m.insert(
            "handler_without_description",
            json!(self.handler_without_desc),
        );
        m.insert("description_without_handler", json!(self.desc_without));
        m
    }
}

fn diagnostics_value() -> Diag {
    let registered: BTreeSet<&str> = HANDLERS.iter().copied().collect();
    let governed: BTreeSet<&str> = gov_named_keys().into_iter().collect();
    let described: BTreeSet<&str> = DESCRIPTIONS.iter().map(|(n, _)| *n).collect();
    let gov_without: Vec<String> = governed
        .difference(&registered)
        .map(|s| (*s).to_string())
        .collect();
    let handler_without_gov: Vec<String> = registered
        .difference(&governed)
        .map(|s| (*s).to_string())
        .collect();
    let handler_without_desc: Vec<String> = registered
        .difference(&described)
        .map(|s| (*s).to_string())
        .collect();
    let desc_without: Vec<String> = described
        .difference(&registered)
        .map(|s| (*s).to_string())
        .collect();
    let ready =
        gov_without.is_empty() && handler_without_gov.is_empty() && handler_without_desc.is_empty();
    Diag {
        ready,
        registered: registered.len(),
        governed: governed.len(),
        described: described.len(),
        gov_without,
        handler_without_gov,
        handler_without_desc,
        desc_without,
    }
}

pub(crate) async fn diagnostics(State(state): State<ToolsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let diag = diagnostics_value();
    let text = format!(
        "{{\"status\":\"ok\",\"diagnostics\":{}}}",
        serde_json::to_string(&diag.to_value()).unwrap_or_else(|_| "{}".into())
    );
    json_text(StatusCode::OK, &text)
}

pub(crate) async fn create_docx(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    create_document(state, headers, body, "docx").await
}
pub(crate) async fn create_xlsx(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    create_document(state, headers, body, "xlsx").await
}
pub(crate) async fn create_pptx(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    create_document(state, headers, body, "pptx").await
}
pub(crate) async fn create_pdf(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    create_document(state, headers, body, "pdf").await
}

async fn create_document(
    state: ToolsState,
    headers: HeaderMap,
    body: axum::body::Bytes,
    kind: &str,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let payload: Value = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(_) => return detail(StatusCode::UNPROCESSABLE_ENTITY, "invalid JSON"),
        }
    };
    let (default_name, bytes, row_count, slide_count) = match render_native_document(&payload, kind)
    {
        Ok(rendered) => rendered,
        Err(err) => return detail(StatusCode::BAD_REQUEST, &err),
    };
    let filename = payload
        .get("filename")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| normalize_ext(s, kind))
        .unwrap_or_else(|| default_name.to_string());
    let path = match state.workspace.resolve(&filename) {
        Ok(p) => p,
        Err(err) => return tool_err(&err.message),
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(err) = std::fs::write(&path, &bytes) {
        return tool_err(&err.to_string());
    }
    let mut result = serde_json::Map::new();
    result.insert("path".into(), json!(state.workspace.relative(&path)));
    result.insert("bytes".into(), json!(bytes.len() as i64));
    result.insert("renderer".into(), json!("native"));
    if let Some(rows) = row_count {
        result.insert("rows".into(), json!(rows));
    }
    if let Some(slides) = slide_count {
        result.insert("slides".into(), json!(slides));
    }
    tool_ok(&state.workspace, Value::Object(result))
}

fn normalize_ext(name: &str, ext: &str) -> String {
    let suffix = format!(".{ext}");
    if name.to_ascii_lowercase().ends_with(&suffix) {
        name.to_string()
    } else {
        format!("{name}{suffix}")
    }
}

type RenderedDocument = (&'static str, Vec<u8>, Option<usize>, Option<usize>);

fn render_native_document(payload: &Value, kind: &str) -> Result<RenderedDocument, String> {
    match kind {
        "docx" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Document");
            let body = payload
                .get("body")
                .or_else(|| payload.get("content"))
                .or_else(|| payload.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let sections: Vec<lattice_render::DocSection> = payload
                .get("sections")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let obj = item.as_object()?;
                            Some(lattice_render::DocSection {
                                heading: obj
                                    .get("heading")
                                    .or_else(|| obj.get("title"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                body: obj
                                    .get("body")
                                    .or_else(|| obj.get("text"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let bytes =
                lattice_render::render_docx(title, body, &sections).map_err(|e| e.to_string())?;
            Ok(("document.docx", bytes, None, None))
        }
        "xlsx" => {
            let sheet_name = payload
                .get("sheet_name")
                .and_then(Value::as_str)
                .unwrap_or("Sheet1");
            let rows: Vec<Vec<lattice_render::Cell>> = payload
                .get("rows")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|row| {
                            row.as_array()
                                .map(|cells| {
                                    cells
                                        .iter()
                                        .map(|cell| match cell {
                                            Value::Null => lattice_render::Cell::Empty,
                                            Value::Number(n) => n
                                                .as_f64()
                                                .map(lattice_render::Cell::Number)
                                                .unwrap_or_else(|| {
                                                    lattice_render::Cell::Text(n.to_string())
                                                }),
                                            Value::String(s) => {
                                                lattice_render::Cell::Text(s.clone())
                                            }
                                            other => lattice_render::Cell::Text(other.to_string()),
                                        })
                                        .collect()
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            let count = rows.len();
            let bytes =
                lattice_render::render_xlsx(sheet_name, &rows).map_err(|e| e.to_string())?;
            Ok(("spreadsheet.xlsx", bytes, Some(count), None))
        }
        "pptx" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Presentation");
            let slides: Vec<lattice_render::Slide> = payload
                .get("slides")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let obj = item.as_object()?;
                            let slide_title = obj
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let bullets = obj
                                .get("bullets")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_else(|| {
                                    obj.get("body")
                                        .and_then(Value::as_str)
                                        .map(|text| text.lines().map(str::to_string).collect())
                                        .unwrap_or_default()
                                });
                            Some(lattice_render::Slide {
                                title: slide_title,
                                bullets,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let count = slides.len();
            let bytes = lattice_render::render_pptx(title, &slides).map_err(|e| e.to_string())?;
            Ok(("presentation.pptx", bytes, None, Some(count)))
        }
        "pdf" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Document");
            let body = payload
                .get("body")
                .or_else(|| payload.get("content"))
                .or_else(|| payload.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let bytes = lattice_render::render_pdf(title, body).map_err(|e| e.to_string())?;
            Ok(("document.pdf", bytes, None, None))
        }
        _ => Err(format!("unsupported format '{kind}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolsurface::tools::gov::governance_for;

    #[test]
    fn registry_diagnostics_remain_ready_with_web_and_inspect_tools() {
        let diag = diagnostics_value();
        assert!(diag.ready, "diagnostics not ready: {:?}", diag.to_value());
        assert!(HANDLERS.contains(&"web_fetch"));
        assert!(HANDLERS.contains(&"web_search"));
        assert!(HANDLERS.contains(&"computer_ui_inspect"));
        assert!(TOOL_CATALOG_BRIEF.contains("web_fetch"));
        assert!(TOOL_CATALOG_BRIEF.contains("web_search"));
        assert!(TOOL_CATALOG_BRIEF.contains("computer_ui_inspect"));

        let wf = governance_for("web_fetch");
        assert_eq!(wf.get("risk"), Some(&json!("read")));
        assert_eq!(wf.get("network"), Some(&json!(true)));
        assert_eq!(wf.get("auto_approve"), Some(&json!(true)));
        assert_eq!(wf.get("sandbox"), Some(&json!("system")));

        let ui = governance_for("computer_ui_inspect");
        assert_eq!(ui.get("risk"), Some(&json!("read")));
        assert_eq!(ui.get("auto_approve"), Some(&json!(true)));
        assert_eq!(ui.get("sandbox"), Some(&json!("system")));
        assert_eq!(ui.get("capability"), Some(&json!("desktop:control")));
        assert_eq!(ui.get("scope"), Some(&json!("host")));
    }
}
