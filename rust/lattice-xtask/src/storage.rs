use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::boundary::{collect_src_files, non_test_prefix, test_only_modules};

const AUDIT_TABLES: [&str; 1] = ["audit_events"];
const SEAL_SOURCE: &str = "rust/lattice-graph-store/src/graph_write/seal.rs";
const MIN_SQLITE: [u32; 3] = [3, 51, 3];

fn tracked_tables(seal: &str) -> Result<BTreeSet<String>, String> {
    let list = seal
        .split_once("pub const TRACKED_TABLES")
        .and_then(|(_, rest)| rest.split_once('='))
        .and_then(|(_, rest)| rest.split_once("];"))
        .map(|(list, _)| list)
        .ok_or_else(|| format!("cannot read TRACKED_TABLES from {SEAL_SOURCE}"))?;
    let tables: BTreeSet<String> = list
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .chain(AUDIT_TABLES.map(str::to_string))
        .collect();
    if tables.len() <= AUDIT_TABLES.len() {
        return Err(format!("TRACKED_TABLES in {SEAL_SOURCE} is empty"));
    }
    Ok(tables)
}

#[derive(Debug, PartialEq, Eq)]
struct Replacement {
    line: usize,
    table: String,
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '{' | '}')
}

fn replacements(source: &str) -> Vec<Replacement> {
    let mut words = Vec::new();
    let mut start = None;
    for (index, c) in source.char_indices() {
        match (is_name(c), start) {
            (true, None) => start = Some(index),
            (false, Some(from)) => {
                words.push((from, &source[from..index]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push((from, &source[from..]));
    }
    let same = |at: usize, expected: &str| {
        words
            .get(at)
            .is_some_and(|(_, word)| word.eq_ignore_ascii_case(expected))
    };
    let mut found = Vec::new();
    for at in 0..words.len() {
        if !same(at, "replace") {
            continue;
        }
        let target = if same(at + 1, "into") {
            at + 2
        } else if at >= 2 && same(at - 1, "or") && same(at - 2, "update") {
            at + 1
        } else {
            continue;
        };
        if let Some((offset, table)) = words.get(target) {
            let table = table.rsplit('.').next().unwrap_or(table);
            found.push(Replacement {
                line: source[..*offset].lines().count().max(1),
                table: table.to_ascii_lowercase(),
            });
        }
    }
    found
}

fn violations(rel_path: &str, source: &str, tracked: &BTreeSet<String>) -> Vec<String> {
    replacements(non_test_prefix(source))
        .into_iter()
        .filter_map(|found| {
            let place = format!("{rel_path}:{}", found.line);
            if tracked.contains(&found.table) {
                Some(format!("{place} replaces rows of `{}`", found.table))
            } else if found.table.contains('{') {
                Some(format!(
                    "{place} replaces rows of a table chosen at run time"
                ))
            } else {
                None
            }
        })
        .collect()
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().split('.').map(str::parse::<u32>);
    let version = [
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    ];
    parts.next().is_none().then_some(version)
}

fn header_version(header: &str) -> Option<[u32; 3]> {
    header.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("#define") && words.next() == Some("SQLITE_VERSION"))
            .then(|| {
                words
                    .next()
                    .and_then(|raw| parse_version(raw.trim_matches('"')))
            })
            .flatten()
    })
}

fn bundled_sqlite(metadata: &Value) -> Result<PathBuf, String> {
    let packages = metadata["packages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let found: Vec<&Value> = packages
        .iter()
        .filter(|package| package["name"] == "libsqlite3-sys")
        .collect();
    let [package] = found.as_slice() else {
        return Err(format!(
            "expected one libsqlite3-sys in the dependency graph, found {}",
            found.len()
        ));
    };
    let bundled = metadata["resolve"]["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["id"] == package["id"]))
        .and_then(|node| node["features"].as_array())
        .is_some_and(|features| features.iter().any(|feature| feature == "bundled"));
    if !bundled {
        return Err("libsqlite3-sys is not bundled, so the SQLite version is not fixed".into());
    }
    package["manifest_path"]
        .as_str()
        .and_then(|path| Path::new(path).parent())
        .map(|dir| dir.join("sqlite3/sqlite3.h"))
        .ok_or_else(|| "libsqlite3-sys has no manifest path".into())
}

fn sqlite_version(root: &Path) -> Result<[u32; 3], String> {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(root.join("rust"))
        .output()
        .map_err(|error| format!("cannot run cargo metadata: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("cargo metadata is unreadable: {error}"))?;
    let header = bundled_sqlite(&metadata)?;
    let text = fs::read_to_string(&header)
        .map_err(|error| format!("cannot read {}: {error}", header.display()))?;
    header_version(&text).ok_or_else(|| format!("no SQLITE_VERSION in {}", header.display()))
}

pub fn run(root: &Path) -> Result<(), String> {
    let seal = fs::read_to_string(root.join(SEAL_SOURCE))
        .map_err(|error| format!("cannot read {SEAL_SOURCE}: {error}"))?;
    let tracked = tracked_tables(&seal)?;
    let mut paths = Vec::new();
    collect_src_files(&root.join("rust"), &mut paths);
    paths.sort();
    let mut sources = Vec::with_capacity(paths.len());
    for path in paths {
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        sources.push((path, text));
    }
    let test_only: BTreeSet<PathBuf> = sources
        .iter()
        .flat_map(|(path, text)| test_only_modules(path, text))
        .collect();
    let mut found = Vec::new();
    for (path, text) in &sources {
        if test_only.contains(path) {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
        found.extend(violations(&rel.replace('\\', "/"), text, &tracked));
    }
    let version = sqlite_version(root)?;
    let shown = version.map(|part| part.to_string()).join(".");
    if version < MIN_SQLITE {
        let wanted = MIN_SQLITE.map(|part| part.to_string()).join(".");
        found.push(format!("bundled SQLite {shown} is older than {wanted}"));
    }
    if !found.is_empty() {
        return Err(format!(
            "storage boundary violations ({}):\n  {}",
            found.len(),
            found.join("\n  ")
        ));
    }
    println!(
        "storage-boundaries: ok ({} tables, {} files, SQLite {shown})",
        tracked.len(),
        sources.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tracked() -> BTreeSet<String> {
        tracked_tables("pub const TRACKED_TABLES: [&str; 2] = [\n \"chunks\",\n \"nodes_v2\",\n];")
            .unwrap()
    }

    #[test]
    fn the_table_list_comes_from_the_seal_and_includes_the_audit_log() {
        assert_eq!(
            tracked().into_iter().collect::<Vec<_>>(),
            ["audit_events", "chunks", "nodes_v2"]
        );
        assert!(tracked_tables("const OTHER: u8 = 1;").is_err());
        assert!(tracked_tables("pub const TRACKED_TABLES: [&str; 0] = [];").is_err());
    }

    #[test]
    fn every_way_of_replacing_a_tracked_row_is_found() {
        for sql in [
            "INSERT OR REPLACE INTO chunks(id) VALUES (1)",
            "insert or\n   replace into\n \"nodes_v2\" VALUES (1)",
            "REPLACE INTO main.audit_events VALUES (1)",
            "UPDATE OR REPLACE chunks SET id = 1",
            "INSERT OR REPLACE INTO {table} VALUES (1)",
        ] {
            assert_eq!(violations("a.rs", sql, &tracked()).len(), 1, "{sql}");
        }
        for sql in [
            "INSERT OR REPLACE INTO graph_meta VALUES (1)",
            "INSERT INTO chunks(id) VALUES (1) ON CONFLICT(id) DO UPDATE SET id = 1",
            "text.replace(\"into\", \"chunks\")",
            "SELECT replace(text, 'a', 'b') FROM chunks",
        ] {
            assert!(violations("a.rs", sql, &tracked()).is_empty(), "{sql}");
        }
    }

    #[test]
    fn findings_name_the_line_and_skip_test_modules() {
        let source = "fn a() {}\nconst S: &str = \"REPLACE INTO chunks\";\n#[cfg(test)]\nmod tests {\n const T: &str = \"REPLACE INTO chunks\";\n}\n";
        assert_eq!(
            violations("a.rs", source, &tracked()),
            ["a.rs:2 replaces rows of `chunks`"]
        );
    }

    #[test]
    fn the_sqlite_version_is_read_from_the_bundled_header() {
        let header =
            "#define SQLITE_VERSION_NUMBER 3051003\n#define SQLITE_VERSION        \"3.51.3\"\n";
        assert_eq!(header_version(header), Some(MIN_SQLITE));
        assert!([3, 9, 0] < MIN_SQLITE && [3, 54, 1] > MIN_SQLITE);
        assert_eq!(header_version("#define OTHER 1"), None);
        let metadata = |features: Value| {
            json!({
                "packages": [{"name": "libsqlite3-sys", "id": "x", "manifest_path": "/r/s/Cargo.toml"}],
                "resolve": {"nodes": [{"id": "x", "features": features}]},
            })
        };
        assert_eq!(
            bundled_sqlite(&metadata(json!(["bundled"]))).unwrap(),
            Path::new("/r/s/sqlite3/sqlite3.h")
        );
        assert!(bundled_sqlite(&metadata(json!([]))).is_err());
    }
}
