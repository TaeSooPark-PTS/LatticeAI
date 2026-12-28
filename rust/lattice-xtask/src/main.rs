mod boundary;
mod closures;
mod layers;
mod move_proof;
mod pins;
mod reexports;
mod storage;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value;

const STATIC_CHECK_SCRIPTS: &[(&str, &str)] = &[
    ("no-comments", "scripts/check_no_comments.mjs"),
    ("max-file-lines", "scripts/check_max_file_lines.mjs"),
    ("markdown-links", "scripts/check_markdown_links.mjs"),
    (
        "current-release-docs",
        "scripts/check_current_release_docs.mjs",
    ),
    ("doc-languages", "scripts/check_doc_languages.mjs"),
];

const JSON_VERSION_FILES: &[&str] = &[
    "package.json",
    "src-tauri/tauri.conf.json",
    "vscode-extension/package.json",
    "browser-extension/manifest.json",
];

const JSON_LOCK_FILES: &[&str] = &["package-lock.json", "vscode-extension/package-lock.json"];

const LINE_VERSION_FILES: &[(&str, &str)] = &[
    ("pyproject.toml", "version = "),
    ("latticeai/__init__.py", "__version__ = "),
    ("rust/Cargo.toml", "version = "),
    ("src-tauri/Cargo.toml", "version = "),
    ("jetbrains-plugin/build.gradle.kts", "version = "),
];

fn repo_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "cannot resolve repository root from lattice-xtask manifest".to_string())
}

fn run_cmd(root: &Path, program: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|err| format!("failed to start {program} {}: {err}", args.join(" ")))?;
    if !status.success() {
        return Err(format!(
            "{program} {} exited with status {}",
            args.join(" "),
            status.code().unwrap_or(1)
        ));
    }
    Ok(())
}

fn read_json_version(path: &Path, nested_info: bool) -> Result<String, String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("invalid JSON in {}: {err}", path.display()))?;
    let version = if nested_info {
        value.get("info").and_then(|v| v.get("version"))
    } else {
        value.get("version")
    };
    version
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing version field in {}", path.display()))
}

fn read_line_version(path: &Path, prefix: &str) -> Result<String, String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix(prefix) {
            let trimmed = rest.trim().trim_matches('"');
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
    }
    Err(format!("missing `{prefix}` in {}", path.display()))
}

fn replace_line_version(path: &Path, prefix: &str, new_version: &str) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut replaced = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if !replaced && line.trim_start().starts_with(prefix) {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            out.push(format!("{indent}{prefix}\"{new_version}\""));
            replaced = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !replaced {
        return Err(format!("could not find `{prefix}` in {}", path.display()));
    }
    let mut joined = out.join("\n");
    if text.ends_with('\n') {
        joined.push('\n');
    }
    fs::write(path, joined).map_err(|err| format!("cannot write {}: {err}", path.display()))
}

fn replace_json_versions(text: &str, old: &str, new: &str, limit: usize) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut replaced = 0;
    while replaced < limit {
        let Some(at) = rest.find("\"version\"") else {
            break;
        };
        let key_end = at + "\"version\"".len();
        let after_key = &rest[key_end..];
        let trimmed = after_key.trim_start();
        let colon_gap = after_key.len() - trimmed.len();
        let Some(after_colon) = trimmed.strip_prefix(':') else {
            out.push_str(&rest[..key_end]);
            rest = &rest[key_end..];
            continue;
        };
        let value_part = after_colon.trim_start();
        let value_gap = after_colon.len() - value_part.len();
        let quoted_old = format!("\"{old}\"");
        if !value_part.starts_with(&quoted_old) {
            out.push_str(&rest[..key_end]);
            rest = &rest[key_end..];
            continue;
        }
        let value_start = key_end + colon_gap + 1 + value_gap;
        out.push_str(&rest[..value_start]);
        out.push_str(&format!("\"{new}\""));
        rest = &rest[value_start + quoted_old.len()..];
        replaced += 1;
    }
    out.push_str(rest);
    (out, replaced)
}

fn update_json_version(path: &Path, new_version: &str, nested_info: bool) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("invalid JSON in {}: {err}", path.display()))?;
    let old_version = read_json_version(path, nested_info)?;
    let mut targets = 1;
    if nested_info {
        let info = value
            .get_mut("info")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| format!("missing info object in {}", path.display()))?;
        info.insert("version".into(), Value::String(new_version.to_string()));
    } else {
        let obj = value
            .as_object_mut()
            .ok_or_else(|| format!("root is not object in {}", path.display()))?;
        obj.insert("version".into(), Value::String(new_version.to_string()));
        if let Some(root_pkg) = obj
            .get_mut("packages")
            .and_then(Value::as_object_mut)
            .and_then(|pkgs| pkgs.get_mut(""))
            .and_then(Value::as_object_mut)
        {
            root_pkg.insert("version".into(), Value::String(new_version.to_string()));
            targets += 1;
        }
    }
    let (rendered, replaced) = replace_json_versions(&text, &old_version, new_version, targets);
    let reparsed: Value = serde_json::from_str(&rendered)
        .map_err(|err| format!("version edit broke JSON in {}: {err}", path.display()))?;
    if replaced != targets || reparsed != value {
        return Err(format!(
            "cannot bump {} in place without touching unrelated fields",
            path.display()
        ));
    }
    fs::write(path, rendered).map_err(|err| format!("cannot write {}: {err}", path.display()))
}

fn check_versions(root: &Path) -> Result<String, String> {
    let expected = read_json_version(&root.join("package.json"), false)?;
    let mut mismatches = Vec::new();
    for rel in JSON_VERSION_FILES {
        let found = read_json_version(&root.join(rel), false)?;
        if found != expected {
            mismatches.push(format!("{rel}: expected {expected}, found {found}"));
        }
    }
    for rel in JSON_LOCK_FILES {
        let path = root.join(rel);
        if path.is_file() {
            let found = read_json_version(&path, false)?;
            if found != expected {
                mismatches.push(format!("{rel}: expected {expected}, found {found}"));
            }
        }
    }
    for &(rel, prefix) in LINE_VERSION_FILES {
        let found = read_line_version(&root.join(rel), prefix)?;
        if found != expected {
            mismatches.push(format!("{rel}: expected {expected}, found {found}"));
        }
    }
    if !mismatches.is_empty() {
        return Err(format!("version mismatch:\n{}", mismatches.join("\n")));
    }
    Ok(expected)
}

fn bump_versions(root: &Path, new_version: &str) -> Result<(), String> {
    validate_semver(new_version)?;
    for rel in JSON_VERSION_FILES {
        update_json_version(&root.join(rel), new_version, false)?;
    }
    for rel in JSON_LOCK_FILES {
        let path = root.join(rel);
        if path.is_file() {
            update_json_version(&path, new_version, false)?;
        }
    }
    for &(rel, prefix) in LINE_VERSION_FILES {
        replace_line_version(&root.join(rel), prefix, new_version)?;
    }
    Ok(())
}

fn validate_semver(raw: &str) -> Result<(), String> {
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() != 3
        || !parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(format!("invalid semver version: {raw}"));
    }
    Ok(())
}

fn run_checks(root: &Path) -> Result<(), String> {
    let version = check_versions(root)?;
    println!("xtask: versions synchronized at {version}");
    for (label, script) in STATIC_CHECK_SCRIPTS {
        println!("xtask: running {label} ({script})");
        run_cmd(root, "node", &[script])?;
    }
    Ok(())
}

fn run_release_check(root: &Path) -> Result<(), String> {
    run_checks(root)?;
    run_cmd(
        root,
        "cargo",
        &[
            "fmt",
            "--manifest-path",
            "rust/Cargo.toml",
            "--all",
            "--",
            "--check",
        ],
    )?;
    run_cmd(
        root,
        "cargo",
        &[
            "clippy",
            "--manifest-path",
            "rust/Cargo.toml",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    Ok(())
}

fn dispatch(args: &[String]) -> Result<(), String> {
    let root = repo_root()?;
    match args.first().map(String::as_str) {
        Some("check") => run_checks(&root),
        Some("move-proof") => move_proof::run(&root, &args[1..]),
        Some("bump-version") => match args.get(1).map(String::as_str) {
            Some("--check") => {
                let version = check_versions(&root)?;
                println!("xtask: all version files match {version}");
                Ok(())
            }
            Some(target) => {
                bump_versions(&root, target)?;
                println!("xtask: bumped all version files to {target}");
                Ok(())
            }
            None => Err("usage: cargo xtask bump-version (--check | X.Y.Z)".into()),
        },
        Some("release-check") => run_release_check(&root),
        Some("layers") => {
            let strict = args.iter().skip(1).any(|arg| arg == "--strict");
            layers::run(&root, strict)?;
            closures::run(&root)?;
            reexports::run(&root)
        }
        Some("harness-boundary") => {
            let strict = args.iter().skip(1).any(|arg| arg == "--strict");
            boundary::run(&root, strict)
        }
        Some("storage-boundaries") => storage::run(&root),
        Some("pin-check") => pins::run(&root),
        _ => Err(
            "usage: cargo xtask <check|bump-version|release-check|move-proof|layers|harness-boundary|storage-boundaries|pin-check>".into(),
        ),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("xtask error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_validation_accepts_three_part_numbers_only() {
        assert!(validate_semver("15.3.0").is_ok());
        assert!(validate_semver("15.3").is_err());
        assert!(validate_semver("v15.3.0").is_err());
    }

    #[test]
    fn version_gate_refuses_a_divergent_extension() {
        let dir =
            std::env::temp_dir().join(format!("lattice-manifest-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for rel in super::JSON_VERSION_FILES {
            let file = dir.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, r#"{"version":"1.2.3"}"#).unwrap();
        }
        for &(rel, prefix) in super::LINE_VERSION_FILES {
            let file = dir.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, format!("{prefix}\"1.2.3\"\n")).unwrap();
        }
        assert_eq!(super::check_versions(&dir).unwrap(), "1.2.3");
        let extension = "browser-extension/manifest.json";
        std::fs::write(dir.join(extension), r#"{"version":"1.2.2"}"#).unwrap();
        let error = super::check_versions(&dir).unwrap_err();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(error.contains("browser-extension/manifest.json: expected 1.2.3, found 1.2.2"));
    }

    #[test]
    fn json_version_edits_preserve_key_order_and_formatting() {
        let text = "{\n  \"name\": \"x\",\n  \"manifest_version\": 3,\n  \"version\" : \"1.0.0\",\n  \"packages\": {\"\": {\"version\": \"1.0.0\"}, \"dep\": {\"version\": \"1.0.0\"}}\n}\n";
        let (out, replaced) = replace_json_versions(text, "1.0.0", "1.0.1", 2);
        assert_eq!(replaced, 2);
        assert_eq!(
            out,
            "{\n  \"name\": \"x\",\n  \"manifest_version\": 3,\n  \"version\" : \"1.0.1\",\n  \"packages\": {\"\": {\"version\": \"1.0.1\"}, \"dep\": {\"version\": \"1.0.0\"}}\n}\n"
        );
        let (untouched, none) =
            replace_json_versions("{\"version\": \"2.0.0\"}", "1.0.0", "1.0.1", 1);
        assert_eq!(none, 0);
        assert_eq!(untouched, "{\"version\": \"2.0.0\"}");
    }
}
