use std::path::{Path, PathBuf};

use fancy_regex::Regex;
use serde_json::{json, Map, Value};

use super::{bool_arg, int_arg, str_arg};
use crate::tools::safe_io::safe_read_bytes;
use crate::tools::sandbox::{ToolError, Workspace, MAX_FILE_BYTES};

const BINARY_EXTENSIONS: [&str; 31] = [
    "7z", "bin", "bz2", "db", "dll", "dylib", "eot", "exe", "gif", "gz", "ico", "jpeg", "jpg",
    "mov", "mp3", "mp4", "o", "pdf", "png", "pyc", "pyo", "so", "sqlite", "tar", "ttf", "wav",
    "webp", "woff", "woff2", "xz", "zip",
];
const SKIPPED_DIRS: [&str; 10] = [
    ".cache",
    ".git",
    ".next",
    ".pytest_cache",
    ".venv",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "venv",
];
const TEXT_EXTENSIONS: [&str; 13] = [
    "css", "csv", "html", "js", "json", "jsx", "md", "py", "ts", "tsx", "txt", "xml", "yaml",
];
const TODO_PATH: &str = ".lattice/todos.json";

pub(super) struct Entry {
    pub(super) path: PathBuf,
    pub(super) is_dir: bool,
    pub(super) is_symlink: bool,
    pub(super) size: Option<u64>,
}

pub(super) fn children(dir: &Path) -> Result<Vec<Entry>, ToolError> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| ToolError::tool(e.to_string()))? {
        let entry = entry.map_err(|e| ToolError::tool(e.to_string()))?;
        let meta =
            std::fs::symlink_metadata(entry.path()).map_err(|e| ToolError::tool(e.to_string()))?;
        out.push(Entry {
            path: entry.path(),
            is_dir: meta.is_dir(),
            is_symlink: meta.file_type().is_symlink(),
            size: meta.is_file().then_some(meta.len()),
        });
    }
    out.sort_by(|a, b| {
        (!a.is_dir, name_of(&a.path).to_lowercase())
            .cmp(&(!b.is_dir, name_of(&b.path).to_lowercase()))
    });
    Ok(out)
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn kind(entry: &Entry) -> &'static str {
    if entry.is_symlink {
        "symlink"
    } else if entry.is_dir {
        "directory"
    } else {
        "file"
    }
}

fn directory(workspace: &Workspace, args: &Map<String, Value>) -> Result<PathBuf, ToolError> {
    let target = workspace.resolve(&str_arg(args, "path", "."))?;
    if !target.is_dir() {
        return Err(ToolError::tool("Path is not a directory."));
    }
    Ok(target)
}

pub(super) fn walk_files(
    root: &Path,
    skip_dirs: bool,
    out: &mut Vec<Entry>,
) -> Result<(), ToolError> {
    for entry in children(root)? {
        if entry.is_symlink {
            continue;
        }
        if entry.is_dir {
            if skip_dirs && SKIPPED_DIRS.contains(&name_of(&entry.path).as_str()) {
                continue;
            }
            walk_files(&entry.path, skip_dirs, out)?;
        } else {
            out.push(entry);
        }
    }
    Ok(())
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn read_text(workspace: &Workspace, path: &Path) -> Result<String, ToolError> {
    let bytes = safe_read_bytes(workspace, path, MAX_FILE_BYTES)?;
    lattice_text::legacy::readable_text(&bytes)
        .ok_or_else(|| ToolError::tool("File is not text in a known encoding."))
}

pub fn list_dir(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let target = workspace.resolve(&str_arg(args, "path", "."))?;
    if !target.exists() {
        return Err(ToolError::tool("Directory does not exist."));
    }
    if !target.is_dir() {
        return Err(ToolError::tool("Path is not a directory."));
    }
    let items: Vec<Value> = children(&target)?
        .iter()
        .map(|e| json!({"name": name_of(&e.path), "path": workspace.relative(&e.path), "type": kind(e), "size": e.size}))
        .collect();
    Ok(
        json!({"root": workspace.root().display().to_string(), "path": workspace.relative(&target), "items": items}),
    )
}

pub fn workspace_tree(
    workspace: &Workspace,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let target = directory(workspace, args)?;
    let max_depth = int_arg(args, "max_depth", 3).clamp(1, 8) as usize;
    let mut entries = Vec::new();
    tree_into(workspace, &target, 1, max_depth, &mut entries)?;
    Ok(
        json!({"root": workspace.root().display().to_string(), "path": workspace.relative(&target), "entries": entries}),
    )
}

fn tree_into(
    workspace: &Workspace,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<Value>,
) -> Result<(), ToolError> {
    for entry in children(dir)? {
        out.push(json!({"path": workspace.relative(&entry.path), "type": kind(&entry), "size": entry.size, "depth": depth}));
        if entry.is_dir && !entry.is_symlink && depth < max_depth {
            tree_into(workspace, &entry.path, depth + 1, max_depth, out)?;
        }
    }
    Ok(())
}

pub fn read_file(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let target = workspace.resolve(&str_arg(args, "path", ""))?;
    if !target.exists() {
        return Err(ToolError::tool("File does not exist."));
    }
    if !target.is_file() {
        return Err(ToolError::tool("Path is not a file."));
    }
    let text = read_text(workspace, &target)?;
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let offset = int_arg(args, "offset", 0).max(0) as usize;
    let limit = int_arg(args, "limit", 0).max(0) as usize;
    let end = if limit == 0 {
        total
    } else {
        total.min(offset + limit)
    };
    let sliced: Vec<&str> = lines.get(offset.min(end)..end).unwrap_or_default().to_vec();
    let mut content = sliced.join("\n");
    if offset == 0 && limit == 0 && text.ends_with('\n') {
        content.push('\n');
    }
    let mut out = json!({"path": workspace.relative(&target), "content": content, "total_lines": total, "start_line": offset + 1, "end_line": end});
    if bool_arg(args, "line_numbers", true) {
        let width = 4.max(if end == 0 { total } else { end }.to_string().len());
        let numbered: Vec<String> = sliced
            .iter()
            .enumerate()
            .map(|(i, line)| format!("{:>width$}\t{line}", offset + i + 1))
            .collect();
        out["numbered"] = json!(numbered.join("\n"));
    }
    Ok(out)
}

fn glob_match(pattern: &[char], text: &[char]) -> bool {
    match (pattern.first(), text.first()) {
        (None, None) => true,
        (Some('*'), _) => {
            glob_match(&pattern[1..], text) || (!text.is_empty() && glob_match(pattern, &text[1..]))
        }
        (Some('?'), Some(_)) => glob_match(&pattern[1..], &text[1..]),
        (Some(p), Some(t)) if p == t => glob_match(&pattern[1..], &text[1..]),
        _ => false,
    }
}

pub(super) fn matches_glob(glob: &str, relative: &str) -> bool {
    let glob = glob.trim_start_matches("**/");
    let target = if glob.contains('/') {
        relative.to_string()
    } else {
        relative.rsplit('/').next().unwrap_or(relative).to_string()
    };
    glob_match(
        &glob.chars().collect::<Vec<_>>(),
        &target.chars().collect::<Vec<_>>(),
    )
}

pub fn grep(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let pattern = str_arg(args, "pattern", "");
    if pattern.is_empty() {
        return Err(ToolError::tool("Pattern is required."));
    }
    let source = if bool_arg(args, "case_insensitive", false) {
        format!("(?i){pattern}")
    } else {
        pattern.clone()
    };
    let regex = Regex::new(&source).map_err(|e| ToolError::tool(format!("Invalid regex: {e}")))?;
    let target = directory(workspace, args)?;
    let glob = str_arg(args, "glob", "");
    let max_results = int_arg(args, "max_results", 50).clamp(1, 500) as usize;
    let context = int_arg(args, "context_lines", 0).clamp(0, 8) as usize;
    let mut files = Vec::new();
    walk_files(&target, true, &mut files)?;
    let (mut matches, mut scanned, mut with_matches) = (Vec::new(), 0usize, 0usize);
    for file in files {
        if matches.len() >= max_results {
            break;
        }
        let relative = workspace.relative(&file.path);
        if BINARY_EXTENSIONS.contains(&extension(&file.path).as_str())
            || file.size.unwrap_or(0) > MAX_FILE_BYTES
            || (!glob.is_empty() && !matches_glob(&glob, &relative))
        {
            continue;
        }
        let Ok(text) = read_text(workspace, &file.path) else {
            continue;
        };
        scanned += 1;
        let lines: Vec<&str> = text.lines().collect();
        let before = matches.len();
        for (index, line) in lines.iter().enumerate() {
            if matches.len() >= max_results {
                break;
            }
            if !regex.is_match(line).unwrap_or(false) {
                continue;
            }
            let mut entry = json!({"path": relative, "line": index + 1, "match": line.chars().take(400).collect::<String>()});
            if context > 0 {
                let lo = index.saturating_sub(context);
                let hi = lines.len().min(index + context + 1);
                entry["context"] = json!((lo..hi).map(|i| json!({"line": i + 1, "text": lines[i].chars().take(200).collect::<String>()})).collect::<Vec<_>>());
            }
            matches.push(entry);
        }
        if matches.len() > before {
            with_matches += 1;
        }
    }
    let truncated = matches.len() >= max_results;
    Ok(
        json!({"pattern": pattern, "matches": matches, "files_scanned": scanned, "files_with_matches": with_matches, "truncated": truncated}),
    )
}

pub fn search_files(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let query = str_arg(args, "query", "");
    if query.is_empty() {
        return Err(ToolError::tool("Query is required."));
    }
    let target = directory(workspace, args)?;
    let max_results = int_arg(args, "max_results", 20).clamp(1, 100) as usize;
    let needle = query.to_lowercase();
    let mut files = Vec::new();
    walk_files(&target, false, &mut files)?;
    let mut matches = Vec::new();
    for file in files {
        if matches.len() >= max_results {
            break;
        }
        if file.size.unwrap_or(0) > MAX_FILE_BYTES
            || !TEXT_EXTENSIONS.contains(&extension(&file.path).as_str())
        {
            continue;
        }
        let Ok(text) = read_text(workspace, &file.path) else {
            continue;
        };
        if let Some((index, line)) = text
            .lines()
            .enumerate()
            .find(|(_, l)| l.to_lowercase().contains(&needle))
        {
            matches.push(json!({"path": workspace.relative(&file.path), "line": index + 1, "preview": line.chars().take(240).collect::<String>()}));
        }
    }
    Ok(json!({"query": query, "matches": matches}))
}

pub fn todo_read(workspace: &Workspace) -> Result<Value, ToolError> {
    let target = workspace.root().join(TODO_PATH);
    if !target.exists() {
        return Ok(json!({"todos": [], "path": TODO_PATH}));
    }
    let todos = read_text(workspace, &target)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_array)
        .unwrap_or_else(|| json!([]));
    Ok(json!({"todos": todos, "path": TODO_PATH}))
}

fn captures(regex: &str, html: &str, limit: usize) -> Vec<String> {
    let Ok(pattern) = Regex::new(regex) else {
        return Vec::new();
    };
    pattern
        .captures_iter(html)
        .filter_map(Result::ok)
        .filter_map(|c| c.get(1).map(|m| m.as_str().trim().to_string()))
        .filter(|s| !s.is_empty())
        .take(limit)
        .collect()
}

pub fn inspect_html(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let target = workspace.resolve(&str_arg(args, "path", ""))?;
    if !target.is_file() {
        return Err(ToolError::tool("HTML file does not exist."));
    }
    if !matches!(extension(&target).as_str(), "html" | "htm") {
        return Err(ToolError::tool("Path is not an HTML file."));
    }
    let html = read_text(workspace, &target)?;
    let attr =
        |tag: &str, name: &str| format!(r#"(?is)<{tag}\b[^>]*?\b{name}\s*=\s*["']([^"']+)["']"#);
    let stylesheets = captures(
        r#"(?is)<link\b(?=[^>]*\brel\s*=\s*["'][^"']*stylesheet)[^>]*?\bhref\s*=\s*["']([^"']+)["']"#,
        &html,
        50,
    );
    let headings: Vec<Value> = Regex::new(r"(?is)<(h[1-3])\b[^>]*>(.*?)</h[1-3]\s*>")
        .map(|re| {
            re.captures_iter(&html)
                .filter_map(Result::ok)
                .filter_map(|c| {
                    let level = c.get(1)?.as_str().to_lowercase();
                    let text = Regex::new(r"(?s)<[^>]+>")
                        .ok()?
                        .replace_all(c.get(2)?.as_str(), "")
                        .trim()
                        .chars()
                        .take(120)
                        .collect::<String>();
                    (!text.is_empty()).then(|| json!({"level": level, "text": text}))
                })
                .take(30)
                .collect()
        })
        .unwrap_or_default();
    let forms = Regex::new(r"(?i)<form\b")
        .map(|re| re.find_iter(&html).count())
        .unwrap_or(0);
    Ok(json!({
        "path": workspace.relative(&target),
        "title": captures(r"(?is)<title\b[^>]*>(.*?)</title\s*>", &html, 1).into_iter().next().unwrap_or_default(),
        "links": captures(&attr("a", "href"), &html, 50),
        "scripts": captures(&attr("script", "src"), &html, 50),
        "stylesheets": stylesheets,
        "images": captures(&attr("img", "src"), &html, 50),
        "forms": forms,
        "headings": headings,
    }))
}

pub fn preview_url(workspace: &Workspace, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let target = workspace.resolve(&str_arg(args, "path", "index.html"))?;
    if !target.is_file() {
        return Err(ToolError::tool("Preview file does not exist."));
    }
    let rel = workspace.relative(&target);
    Ok(json!({
        "path": rel,
        "local_url": format!("http://127.0.0.1:4825/agent-files/{rel}"),
        "note": "Use the server host or /web Telegram link host instead of 127.0.0.1 from a phone.",
    }))
}
