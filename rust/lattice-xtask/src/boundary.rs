use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct BoundaryRule {
    pub id: String,
    pub name: String,
    pub patterns: Vec<String>,
    pub allowed_prefixes: Vec<String>,
    pub warn_only_prefixes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub rule_id: String,
    pub rule_name: String,
    pub rel_path: String,
    pub line: usize,
    pub pattern: String,
    pub warn_only: bool,
}

fn read_string_vec(obj: &Value, key: &str) -> Result<Vec<String>, String> {
    let arr = obj
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing `{key}` array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("non-string element in `{key}`"))?;
        out.push(s.to_string());
    }
    Ok(out)
}

pub fn load_rules(path: &Path) -> Result<Vec<BoundaryRule>, String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("invalid JSON in {}: {err}", path.display()))?;
    if value.get("schema").and_then(Value::as_str) != Some("lattice.harness-boundary.v1") {
        return Err(format!("unexpected schema in {}", path.display()));
    }
    let items = value
        .get("rules")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing rules array in {}", path.display()))?;
    let mut rules = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "rule missing `id`".to_string())?
            .to_string();
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("rule {id} missing `name`"))?
            .to_string();
        rules.push(BoundaryRule {
            id,
            name,
            patterns: read_string_vec(item, "patterns")?,
            allowed_prefixes: read_string_vec(item, "allowed_prefixes")?,
            warn_only_prefixes: read_string_vec(item, "warn_only_prefixes")?,
        });
    }
    Ok(rules)
}

pub(crate) fn collect_src_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if matches!(name, "target" | "tests" | "benches" | "examples") {
                continue;
            }
            collect_src_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name.ends_with("_tests.rs") || file_name == "tests.rs" {
                continue;
            }
            if path.components().any(|c| c.as_os_str() == "src") {
                out.push(path);
            }
        }
    }
}

fn module_item(line: &str) -> Option<&str> {
    let mut rest = line.trim();
    for visibility in ["pub(crate) ", "pub(super) ", "pub "] {
        if let Some(stripped) = rest.strip_prefix(visibility) {
            rest = stripped;
            break;
        }
    }
    rest.strip_prefix("mod ")
}

pub(crate) fn non_test_prefix(content: &str) -> &str {
    let marker = "\n#[cfg(test)]\n";
    let mut from = 0;
    while let Some(found) = content[from..].find(marker) {
        let idx = from + found;
        let next = content[idx + marker.len()..].lines().next().unwrap_or("");
        if module_item(next).is_some_and(|item| item.trim_end().ends_with('{')) {
            return &content[..idx];
        }
        from = idx + marker.len();
    }
    content
}

pub fn test_only_modules(path: &Path, content: &str) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let base = if matches!(stem, "lib" | "main" | "mod") {
        dir.to_path_buf()
    } else {
        dir.join(stem)
    };
    let lines: Vec<&str> = content.lines().collect();
    lines
        .windows(2)
        .filter(|pair| pair[0].trim() == "#[cfg(test)]")
        .filter_map(|pair| module_item(pair[1]))
        .filter_map(|item| item.trim_end().strip_suffix(';'))
        .flat_map(|name| {
            [
                base.join(format!("{name}.rs")),
                base.join(name).join("mod.rs"),
            ]
        })
        .collect()
}

pub fn scan_text(rel_path: &str, content: &str, rules: &[BoundaryRule]) -> Vec<Finding> {
    if rel_path.starts_with("rust/lattice-xtask/") || rel_path.starts_with("rust/lattice-bench/") {
        return Vec::new();
    }
    let body = non_test_prefix(content);
    let mut findings = Vec::new();
    for rule in rules {
        if rule
            .allowed_prefixes
            .iter()
            .any(|prefix| rel_path.starts_with(prefix))
        {
            continue;
        }
        let warn_only = rule
            .warn_only_prefixes
            .iter()
            .any(|prefix| rel_path.starts_with(prefix));
        for (idx, line) in body.lines().enumerate() {
            for pattern in &rule.patterns {
                if line.contains(pattern) {
                    findings.push(Finding {
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        rel_path: rel_path.to_string(),
                        line: idx + 1,
                        pattern: pattern.clone(),
                        warn_only,
                    });
                }
            }
        }
    }
    findings
}

pub fn run(root: &Path, strict_all: bool) -> Result<(), String> {
    let rules = load_rules(&root.join("rust/lattice-xtask/boundary.json"))?;
    let mut files = Vec::new();
    collect_src_files(&root.join("rust"), &mut files);
    files.sort();
    let sources: Vec<(PathBuf, String)> = files
        .into_iter()
        .filter_map(|path| {
            fs::read_to_string(&path)
                .ok()
                .map(|content| (path, content))
        })
        .collect();
    let test_only: std::collections::BTreeSet<PathBuf> = sources
        .iter()
        .flat_map(|(path, content)| test_only_modules(path, content))
        .collect();
    let mut blocking = Vec::new();
    let mut warnings = 0usize;
    for (path, content) in &sources {
        if test_only.contains(path) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        for finding in scan_text(&rel_str, content, &rules) {
            let line = format!(
                "{} ({}) {}:{} matched `{}`",
                finding.rule_id, finding.rule_name, finding.rel_path, finding.line, finding.pattern
            );
            if finding.warn_only && !strict_all {
                warnings += 1;
            } else {
                blocking.push(line);
            }
        }
    }
    if !blocking.is_empty() {
        return Err(format!(
            "harness boundary violations ({}):\n  {}",
            blocking.len(),
            blocking.join("\n  ")
        ));
    }
    println!(
        "harness-boundary: ok (0 blocking violations, {warnings} tracked legacy warnings across {} rules)",
        rules.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_respects_allowed_prefixes_and_test_sections() {
        let rules = vec![BoundaryRule {
            id: "R3".into(),
            name: "onnx-sessions".into(),
            patterns: vec!["ort::session".into()],
            allowed_prefixes: vec!["rust/lattice-rag/src/".into()],
            warn_only_prefixes: vec![],
        }];
        let allowed = scan_text("rust/lattice-rag/src/onnx.rs", "use ort::session;", &rules);
        assert!(allowed.is_empty());

        let blocked = scan_text("rust/lattice-host/src/main.rs", "use ort::session;", &rules);
        assert_eq!(blocked.len(), 1);
        assert!(!blocked[0].warn_only);

        let in_tests = scan_text(
            "rust/lattice-host/src/main.rs",
            "fn ok() {}\n#[cfg(test)]\nmod tests {\n    use ort::session;\n}\n",
            &rules,
        );
        assert!(in_tests.is_empty());

        let in_crate_tests = scan_text(
            "rust/lattice-host/src/main.rs",
            "fn ok() {}\n#[cfg(test)]\npub(crate) mod tests {\n    use ort::session;\n}\n",
            &rules,
        );
        assert!(in_crate_tests.is_empty());

        let gated_item = scan_text(
            "rust/lattice-host/src/main.rs",
            "#[cfg(test)]\nmod fixtures;\nuse ort::session;\n",
            &rules,
        );
        assert_eq!(gated_item.len(), 1);
    }

    #[test]
    fn test_only_file_modules_resolve_next_to_their_declaration() {
        let content =
            "mod live;\n#[cfg(test)]\npub(crate) mod harness;\n#[cfg(test)]\nmod tests {\n}\n";
        let from_mod = test_only_modules(Path::new("crate/src/agentloop/mod.rs"), content);
        assert_eq!(
            from_mod,
            [
                PathBuf::from("crate/src/agentloop/harness.rs"),
                PathBuf::from("crate/src/agentloop/harness/mod.rs"),
            ]
        );
        let from_file = test_only_modules(Path::new("crate/src/runtime.rs"), content);
        assert_eq!(from_file[0], PathBuf::from("crate/src/runtime/harness.rs"));
        assert!(test_only_modules(Path::new("crate/src/lib.rs"), "mod live;\n").is_empty());
    }

    #[test]
    fn http_clients_outside_the_factory_block_in_every_crate() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("boundary.json");
        let rules = load_rules(&root).expect("rules");
        let http = rules.iter().find(|rule| rule.id == "R5").expect("R5 rule");
        assert!(http.warn_only_prefixes.is_empty());
        for snippet in [
            "let c = reqwest::Client::new();",
            "let c = Client::builder().build();",
            "let c = reqwest::ClientBuilder::new().build();",
            "let c = reqwest::Client::default();",
        ] {
            let findings = scan_text("rust/lattice-agent/src/tools/web/mod.rs", snippet, &rules);
            assert_eq!(findings.len(), 1, "{snippet}");
            assert!(!findings[0].warn_only, "{snippet}");
        }
        let factory = scan_text(
            "rust/lattice-base/src/inference/http_client.rs",
            "let b = reqwest::ClientBuilder::new();",
            &rules,
        );
        assert!(factory.is_empty());
    }

    #[test]
    fn endpoints_engines_tasks_and_raw_routes_block_outside_their_owners() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("boundary.json");
        let rules = load_rules(&root).expect("rules");
        for (id, path, snippet) in [
            (
                "R1",
                "rust/lattice-chat/src/worker.rs",
                "let url = \"/v1/chat/completions\";",
            ),
            (
                "R2",
                "rust/lattice-platform-agent/src/toolsurface/mod.rs",
                "let bin = \"llama-server\";",
            ),
            (
                "R4",
                "rust/lattice-chat/src/pipeline/answers.rs",
                "tokio::spawn(async move { work().await });",
            ),
            (
                "R6",
                "rust/lattice-agent/src/surface/looproutes.rs",
                "let app = axum::Router::route(app, \"/x\", get(handler));",
            ),
            (
                "R8",
                "rust/lattice-platform-agent/src/toolsurface/mcp.rs",
                "axum::serve(listener, app).await",
            ),
        ] {
            let rule = rules.iter().find(|rule| rule.id == id).expect("rule");
            assert!(rule.warn_only_prefixes.is_empty(), "{id}");
            let findings = scan_text(path, snippet, &rules);
            assert_eq!(findings.len(), 1, "{id}");
            assert!(!findings[0].warn_only, "{id}");
        }
        let owner = scan_text(
            "rust/lattice-base/src/inference/llm_http/openai.rs",
            "let url = \"/v1/chat/completions\";",
            &rules,
        );
        assert!(owner.is_empty());
        let sealed = scan_text(
            "rust/lattice-host/src/gateway/mod.rs",
            "let served = axum::serve(",
            &rules,
        );
        assert!(sealed.is_empty());
    }
}
