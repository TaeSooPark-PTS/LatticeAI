use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::layers::count_rs_lines;

/// A package whose normal dependencies, on every platform, must stay free of
/// the named crates. A trailing `*` matches by prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Closure {
    package: String,
    reason: String,
    forbid: Vec<String>,
}

/// The only packages that may name a dependency in their own manifest. The list
/// may shrink; an entry that no longer uses the dependency must be removed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owners {
    dependency: String,
    reason: String,
    packages: BTreeSet<String>,
}

/// The most source lines a package may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ceiling {
    package: String,
    reason: String,
    lines: usize,
}

#[derive(Debug, Default)]
struct Config {
    closures: Vec<Closure>,
    owners: Vec<Owners>,
    ceilings: Vec<Ceiling>,
}

#[derive(Debug, Default)]
struct Graph {
    names: BTreeMap<String, String>,
    normal: BTreeMap<String, Vec<String>>,
    members: BTreeMap<String, String>,
    declared: BTreeMap<String, BTreeSet<String>>,
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|found| !found.trim().is_empty())
        .ok_or_else(|| format!("closures.json entry is missing `{key}`"))
}

fn texts(value: &Value, key: &str) -> Result<Vec<String>, String> {
    let items = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("closures.json entry is missing the `{key}` list"))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("`{key}` holds a value that is not text"))
        })
        .collect()
}

fn parse_config(raw: &str) -> Result<Config, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|err| format!("invalid closures.json: {err}"))?;
    if value.get("schema").and_then(Value::as_str) != Some("lattice.closures.v1") {
        return Err("unexpected schema in closures.json".into());
    }
    let list = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("closures.json has no `{key}` list"))
    };
    let closures = list("closures")?
        .iter()
        .map(|item| {
            Ok(Closure {
                package: text(item, "package")?.to_string(),
                reason: text(item, "reason")?.to_string(),
                forbid: texts(item, "forbid")?,
            })
        })
        .collect::<Result<_, String>>()?;
    let owners = list("owners")?
        .iter()
        .map(|item| {
            Ok(Owners {
                dependency: text(item, "dependency")?.to_string(),
                reason: text(item, "reason")?.to_string(),
                packages: texts(item, "packages")?.into_iter().collect(),
            })
        })
        .collect::<Result<_, String>>()?;
    let ceilings = list("ceilings")?
        .iter()
        .map(|item| {
            Ok(Ceiling {
                package: text(item, "package")?.to_string(),
                reason: text(item, "reason")?.to_string(),
                lines: item
                    .get("lines")
                    .and_then(Value::as_u64)
                    .and_then(|lines| usize::try_from(lines).ok())
                    .ok_or("closures.json ceiling is missing `lines`")?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Config {
        closures,
        owners,
        ceilings,
    })
}

fn is_normal(edge: &Value) -> bool {
    edge.get("dep_kinds")
        .and_then(Value::as_array)
        .is_none_or(|kinds| {
            kinds
                .iter()
                .any(|kind| kind.get("kind").is_none_or(Value::is_null))
        })
}

fn parse_graph(metadata: &Value) -> Result<Graph, String> {
    let mut graph = Graph::default();
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or("cargo metadata has no packages")?;
    let members: BTreeSet<&str> = metadata
        .get("workspace_members")
        .and_then(Value::as_array)
        .ok_or("cargo metadata has no workspace members")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for package in packages {
        let (Some(id), Some(name)) = (
            package.get("id").and_then(Value::as_str),
            package.get("name").and_then(Value::as_str),
        ) else {
            return Err("cargo metadata lists a package without id or name".into());
        };
        graph.names.insert(id.to_string(), name.to_string());
        if members.contains(id) {
            graph.members.insert(name.to_string(), id.to_string());
            let declared = package
                .get("dependencies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|dep| dep.get("kind").is_none_or(Value::is_null))
                .filter_map(|dep| dep.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect();
            graph.declared.insert(name.to_string(), declared);
        }
    }
    let nodes = metadata
        .pointer("/resolve/nodes")
        .and_then(Value::as_array)
        .ok_or("cargo metadata has no resolved graph")?;
    for node in nodes {
        let Some(id) = node.get("id").and_then(Value::as_str) else {
            return Err("cargo metadata lists a node without id".into());
        };
        let edges = node
            .get("deps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|edge| is_normal(edge))
            .filter_map(|edge| edge.get("pkg").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        graph.normal.insert(id.to_string(), edges);
    }
    Ok(graph)
}

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == pattern,
    }
}

/// The shortest chain of normal dependencies from `package` to each forbidden
/// crate it reaches.
fn forbidden_chains(graph: &Graph, closure: &Closure) -> Result<Vec<String>, String> {
    let start = graph
        .members
        .get(&closure.package)
        .ok_or_else(|| format!("`{}` is not a workspace package", closure.package))?;
    let mut came_from: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([start.as_str()]);
    let mut found = Vec::new();
    while let Some(id) = queue.pop_front() {
        let name = graph.names.get(id).map(String::as_str).unwrap_or(id);
        if id != start && closure.forbid.iter().any(|pattern| matches(pattern, name)) {
            let mut chain = vec![name];
            let mut at = id;
            while let Some(parent) = came_from.get(at) {
                chain.push(graph.names.get(*parent).map_or(parent, String::as_str));
                at = parent;
            }
            chain.reverse();
            found.push(chain.join(" -> "));
            continue;
        }
        for next in graph.normal.get(id).into_iter().flatten() {
            if next != start && !came_from.contains_key(next.as_str()) {
                came_from.insert(next, id);
                queue.push_back(next);
            }
        }
    }
    Ok(found)
}

fn owner_errors(graph: &Graph, owners: &Owners) -> Vec<String> {
    let users: BTreeSet<&String> = graph
        .declared
        .iter()
        .filter(|(_, deps)| deps.contains(&owners.dependency))
        .map(|(name, _)| name)
        .collect();
    let listed: BTreeSet<&String> = owners.packages.iter().collect();
    let added = users.difference(&listed).map(|name| {
        format!(
            "{name} may not depend on {} ({})",
            owners.dependency, owners.reason
        )
    });
    let stale = listed.difference(&users).map(|name| {
        format!(
            "{name} no longer depends on {}; remove it from closures.json",
            owners.dependency
        )
    });
    added.chain(stale).collect()
}

fn ceiling_error(ceiling: &Ceiling, lines: usize) -> Option<String> {
    (lines > ceiling.lines).then(|| {
        format!(
            "{} has {lines} source lines, over its ceiling of {} ({})",
            ceiling.package, ceiling.lines, ceiling.reason
        )
    })
}

fn check(graph: &Graph, config: &Config, lines_of: &dyn Fn(&str) -> usize) -> Result<(), String> {
    let mut errors = Vec::new();
    for closure in &config.closures {
        for chain in forbidden_chains(graph, closure)? {
            errors.push(format!("{chain} ({})", closure.reason));
        }
    }
    errors.extend(
        config
            .owners
            .iter()
            .flat_map(|owner| owner_errors(graph, owner)),
    );
    for ceiling in &config.ceilings {
        if !graph.members.contains_key(&ceiling.package) {
            return Err(format!("`{}` is not a workspace package", ceiling.package));
        }
        errors.extend(ceiling_error(ceiling, lines_of(&ceiling.package)));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "closure rules broken ({}):\n  {}",
            errors.len(),
            errors.join("\n  ")
        ))
    }
}

pub fn run(root: &Path) -> Result<(), String> {
    let path = root.join("rust/lattice-xtask/closures.json");
    let raw = fs::read_to_string(&path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let config = parse_config(&raw)?;
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
            "rust/Cargo.toml",
        ])
        .current_dir(root)
        .output()
        .map_err(|err| format!("failed to run cargo metadata: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("invalid cargo metadata JSON: {err}"))?;
    check(&parse_graph(&metadata)?, &config, &|package| {
        count_rs_lines(&root.join("rust").join(package).join("src"))
    })?;
    println!(
        "closures: ok ({} packages, {} owned dependencies, {} line ceilings)",
        config.closures.len(),
        config.owners.len(),
        config.ceilings.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn metadata() -> Value {
        let normal = json!([{ "kind": null }]);
        json!({
            "workspace_members": ["helper", "host"],
            "packages": [
                { "id": "helper", "name": "helper", "dependencies": [
                    { "name": "middle", "kind": null },
                    { "name": "reqwest", "kind": "dev" }
                ] },
                { "id": "host", "name": "host", "dependencies": [
                    { "name": "reqwest", "kind": null }
                ] },
                { "id": "middle", "name": "middle", "dependencies": [] },
                { "id": "hyper-util", "name": "hyper-util", "dependencies": [] },
                { "id": "reqwest", "name": "reqwest", "dependencies": [] }
            ],
            "resolve": { "nodes": [
                { "id": "helper", "deps": [
                    { "pkg": "middle", "dep_kinds": normal },
                    { "pkg": "reqwest", "dep_kinds": [{ "kind": "dev" }] }
                ] },
                { "id": "middle", "deps": [
                    { "pkg": "hyper-util", "dep_kinds": normal }
                ] },
                { "id": "hyper-util", "deps": [] },
                { "id": "reqwest", "deps": [] },
                { "id": "host", "deps": [
                    { "pkg": "reqwest", "dep_kinds": normal }
                ] }
            ] }
        })
    }

    fn closure(forbid: &[&str]) -> Closure {
        Closure {
            package: "helper".into(),
            reason: "no network".into(),
            forbid: forbid.iter().map(ToString::to_string).collect(),
        }
    }

    fn owners(packages: &[&str]) -> Owners {
        Owners {
            dependency: "reqwest".into(),
            reason: "egress".into(),
            packages: packages.iter().map(ToString::to_string).collect(),
        }
    }

    fn verdict(closures: &[Closure], owners: &[Owners]) -> Result<(), String> {
        let config = Config {
            closures: closures.to_vec(),
            owners: owners.to_vec(),
            ceilings: Vec::new(),
        };
        check(&parse_graph(&metadata()).unwrap(), &config, &|_| 0)
    }

    #[test]
    fn an_indirect_forbidden_crate_is_reported_with_its_chain() {
        let error = verdict(&[closure(&["hyper*"])], &[]).unwrap_err();
        assert!(error.contains("helper -> middle -> hyper-util"), "{error}");
    }

    #[test]
    fn dev_dependencies_do_not_reach_the_shipped_program() {
        assert_eq!(verdict(&[closure(&["reqwest"])], &[]), Ok(()));
    }

    #[test]
    fn a_new_owner_and_a_stale_owner_both_fail() {
        assert_eq!(verdict(&[], &[owners(&["host"])]), Ok(()));
        let added = verdict(&[], &[owners(&[])]).unwrap_err();
        assert!(added.contains("host may not depend on reqwest"), "{added}");
        let stale = verdict(&[], &[owners(&["host", "helper"])]).unwrap_err();
        assert!(stale.contains("helper no longer depends"), "{stale}");
    }

    #[test]
    fn an_unknown_package_is_an_error_and_not_a_pass() {
        let mut missing = closure(&["reqwest"]);
        missing.package = "renamed".into();
        assert!(verdict(&[missing], &[]).is_err());
    }

    #[test]
    fn a_package_over_its_line_ceiling_fails() {
        let config = Config {
            ceilings: vec![Ceiling {
                package: "helper".into(),
                reason: "contract".into(),
                lines: 10,
            }],
            ..Config::default()
        };
        let graph = parse_graph(&metadata()).unwrap();
        assert_eq!(check(&graph, &config, &|_| 10), Ok(()));
        assert!(check(&graph, &config, &|_| 11).is_err());
    }
}
