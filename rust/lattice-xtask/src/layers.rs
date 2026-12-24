use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    L0,
    L1,
    L2,
    L3,
    L4,
    Dev,
}

impl Layer {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "L0" => Ok(Self::L0),
            "L1" => Ok(Self::L1),
            "L2" => Ok(Self::L2),
            "L3" => Ok(Self::L3),
            "L4" => Ok(Self::L4),
            "Dev" => Ok(Self::Dev),
            _ => Err(format!("unknown layer `{raw}`")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::L4 => "L4",
            Self::Dev => "Dev",
        }
    }

    pub fn allows_dep(self, target: Self) -> bool {
        match (self, target) {
            (Self::Dev, _) => true,
            (_, Self::Dev) => false,
            (Self::L0, Self::L0) => true,
            (Self::L1, Self::L0) => true,
            (Self::L2, Self::L0 | Self::L1) => true,
            (Self::L3, Self::L0 | Self::L1 | Self::L2) => true,
            (Self::L4, _) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CrateSpec {
    pub layer: Layer,
    pub enforce: bool,
    pub warn_dependencies: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct DevAllow {
    pub from: String,
    pub to: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct LayerConfig {
    pub crates: BTreeMap<String, CrateSpec>,
    pub allow_dev: Vec<DevAllow>,
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub is_dev: bool,
}

#[derive(Debug, Clone)]
pub struct Violation {
    pub from: String,
    pub from_layer: Layer,
    pub to: String,
    pub to_layer: Layer,
    pub is_dev: bool,
    pub enforced: bool,
}

#[derive(Debug, Clone)]
pub struct LayerReport {
    pub unassigned: Vec<String>,
    pub violations: Vec<Violation>,
    pub critical_path: Vec<(String, usize)>,
    pub critical_lines: usize,
    pub total_lines: usize,
}

pub fn load_config(path: &Path) -> Result<LayerConfig, String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("invalid JSON in {}: {err}", path.display()))?;
    if value.get("schema").and_then(Value::as_str) != Some("lattice.layers.v1") {
        return Err(format!("unexpected schema in {}", path.display()));
    }
    let crates_obj = value
        .get("crates")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("missing crates map in {}", path.display()))?;
    let mut crates = BTreeMap::new();
    for (name, spec) in crates_obj {
        let layer_str = spec
            .get("layer")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("missing layer for crate `{name}`"))?;
        let enforce = spec
            .get("enforce")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let warn_dependencies = spec
            .get("warn_dependencies")
            .map(|deps| serde_json::from_value(deps.clone()))
            .transpose()
            .map_err(|e| format!("invalid warn_dependencies for `{name}`: {e}"))?
            .unwrap_or_default();
        crates.insert(
            name.clone(),
            CrateSpec {
                layer: Layer::parse(layer_str)?,
                enforce,
                warn_dependencies,
            },
        );
    }
    let mut allow_dev = Vec::new();
    if let Some(items) = value.get("allow_dev").and_then(Value::as_array) {
        for item in items {
            let from = item
                .get("from")
                .and_then(Value::as_str)
                .ok_or_else(|| "allow_dev entry missing `from`".to_string())?;
            let to = item
                .get("to")
                .and_then(Value::as_str)
                .ok_or_else(|| "allow_dev entry missing `to`".to_string())?;
            let reason = item
                .get("reason")
                .and_then(Value::as_str)
                .filter(|r| !r.trim().is_empty())
                .ok_or_else(|| format!("allow_dev {from} -> {to} missing non-empty reason"))?;
            allow_dev.push(DevAllow {
                from: from.to_string(),
                to: to.to_string(),
                reason: reason.to_string(),
            });
        }
    }
    Ok(LayerConfig { crates, allow_dev })
}

#[derive(Debug, Clone)]
pub struct WorkspaceGraph {
    pub workspace: BTreeSet<String>,
    pub edges: Vec<Edge>,
    pub manifests: BTreeMap<String, PathBuf>,
}

pub fn load_workspace_graph(root: &Path) -> Result<WorkspaceGraph, String> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
            "rust/Cargo.toml",
        ])
        .current_dir(root)
        .output()
        .map_err(|err| format!("failed to run cargo metadata: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo metadata failed: {stderr}"));
    }
    let meta: Value = serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("invalid cargo metadata JSON: {err}"))?;
    let packages = meta
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| "cargo metadata missing packages".to_string())?;
    let mut workspace = BTreeSet::new();
    let mut manifests = BTreeMap::new();
    for pkg in packages {
        if let Some(name) = pkg.get("name").and_then(Value::as_str) {
            workspace.insert(name.to_string());
            if let Some(manifest) = pkg.get("manifest_path").and_then(Value::as_str) {
                if let Some(dir) = Path::new(manifest).parent() {
                    manifests.insert(name.to_string(), dir.to_path_buf());
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut edges = Vec::new();
    for pkg in packages {
        let Some(from) = pkg.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(deps) = pkg.get("dependencies").and_then(Value::as_array) else {
            continue;
        };
        for dep in deps {
            let Some(to) = dep.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !workspace.contains(to) {
                continue;
            }
            let kind = dep.get("kind").and_then(Value::as_str);
            let is_dev = kind == Some("dev");
            let key = (from.to_string(), to.to_string(), is_dev);
            if seen.insert(key) {
                edges.push(Edge {
                    from: from.to_string(),
                    to: to.to_string(),
                    is_dev,
                });
            }
        }
    }
    Ok(WorkspaceGraph {
        workspace,
        edges,
        manifests,
    })
}

pub fn count_rs_lines(dir: &Path) -> usize {
    let mut total = 0;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += count_rs_lines(&path);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            if let Ok(content) = fs::read_to_string(&path) {
                total += content.lines().count();
            }
        }
    }
    total
}

fn compute_critical_path(
    crates: &BTreeSet<String>,
    edges: &[Edge],
    lines: &BTreeMap<String, usize>,
    config: &LayerConfig,
) -> (Vec<(String, usize)>, usize, usize) {
    let mut deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in crates {
        if config.crates.get(name).map(|s| s.layer) == Some(Layer::Dev) {
            continue;
        }
        deps.insert(name.clone(), Vec::new());
    }
    for edge in edges {
        if edge.is_dev {
            continue;
        }
        if deps.contains_key(&edge.from) && deps.contains_key(&edge.to) {
            if let Some(list) = deps.get_mut(&edge.from) {
                list.push(edge.to.clone());
            }
        }
    }
    let mut memo: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    fn visit(
        node: &str,
        deps: &BTreeMap<String, Vec<String>>,
        lines: &BTreeMap<String, usize>,
        memo: &mut BTreeMap<String, (usize, Vec<String>)>,
        visiting: &mut BTreeSet<String>,
    ) -> (usize, Vec<String>) {
        if let Some(found) = memo.get(node) {
            return found.clone();
        }
        if !visiting.insert(node.to_string()) {
            return (0, Vec::new());
        }
        let mut best_weight = 0usize;
        let mut best_chain = Vec::new();
        if let Some(children) = deps.get(node) {
            for child in children {
                let (w, chain) = visit(child, deps, lines, memo, visiting);
                if w > best_weight {
                    best_weight = w;
                    best_chain = chain;
                }
            }
        }
        visiting.remove(node);
        let own = *lines.get(node).unwrap_or(&0);
        best_chain.push(node.to_string());
        let result = (best_weight + own, best_chain);
        memo.insert(node.to_string(), result.clone());
        result
    }
    let mut best_total = 0usize;
    let mut best_chain = Vec::new();
    let mut visiting = BTreeSet::new();
    for node in deps.keys() {
        let (w, chain) = visit(node, &deps, lines, &mut memo, &mut visiting);
        if w > best_total {
            best_total = w;
            best_chain = chain;
        }
    }
    let path = best_chain
        .into_iter()
        .map(|name| {
            let n = *lines.get(&name).unwrap_or(&0);
            (name, n)
        })
        .collect();
    let total_lines = deps.keys().map(|k| *lines.get(k).unwrap_or(&0)).sum();
    (path, best_total, total_lines)
}

pub fn evaluate(
    workspace: &BTreeSet<String>,
    edges: &[Edge],
    lines: &BTreeMap<String, usize>,
    config: &LayerConfig,
) -> LayerReport {
    let mut unassigned = Vec::new();
    for name in workspace {
        if !config.crates.contains_key(name) {
            unassigned.push(name.clone());
        }
    }
    let mut violations = Vec::new();
    for edge in edges {
        let (Some(from_spec), Some(to_spec)) =
            (config.crates.get(&edge.from), config.crates.get(&edge.to))
        else {
            continue;
        };
        if from_spec.layer.allows_dep(to_spec.layer) {
            continue;
        }
        if edge.is_dev
            && config
                .allow_dev
                .iter()
                .any(|a| a.from == edge.from && a.to == edge.to && !a.reason.is_empty())
        {
            continue;
        }
        violations.push(Violation {
            from: edge.from.clone(),
            from_layer: from_spec.layer,
            to: edge.to.clone(),
            to_layer: to_spec.layer,
            is_dev: edge.is_dev,
            enforced: from_spec.enforce
                && (edge.is_dev || !from_spec.warn_dependencies.contains(&edge.to)),
        });
    }
    let (critical_path, critical_lines, total_lines) =
        compute_critical_path(workspace, edges, lines, config);
    LayerReport {
        unassigned,
        violations,
        critical_path,
        critical_lines,
        total_lines,
    }
}

pub fn run(root: &Path, strict_all: bool) -> Result<(), String> {
    let config_path = root.join("rust/lattice-xtask/layers.json");
    let config = load_config(&config_path)?;
    let graph = load_workspace_graph(root)?;
    let mut lines = BTreeMap::new();
    for (name, dir) in &graph.manifests {
        lines.insert(name.clone(), count_rs_lines(&dir.join("src")));
    }
    let report = evaluate(&graph.workspace, &graph.edges, &lines, &config);
    let chain_summary: Vec<String> = report
        .critical_path
        .iter()
        .map(|(name, n)| format!("{name}({n})"))
        .collect();
    let pct = if report.total_lines == 0 {
        0.0
    } else {
        (report.critical_lines as f64 / report.total_lines as f64) * 100.0
    };
    println!(
        "layers: critical path = {} / {} src lines ({:.1}%): {}",
        report.critical_lines,
        report.total_lines,
        pct,
        chain_summary.join(" -> ")
    );
    let mut blocking = Vec::new();
    for missing in &report.unassigned {
        blocking.push(format!(
            "unassigned crate `{missing}` (add to rust/lattice-xtask/layers.json)"
        ));
    }
    let mut warnings = 0usize;
    for v in &report.violations {
        let kind = if v.is_dev { "dev-dep" } else { "dep" };
        let line = format!(
            "{} ({}) --{kind}--> {} ({})",
            v.from,
            v.from_layer.label(),
            v.to,
            v.to_layer.label()
        );
        if v.enforced || strict_all {
            blocking.push(line);
        } else {
            warnings += 1;
            println!("layers warning (non-enforced): {line}");
        }
    }
    if !blocking.is_empty() {
        return Err(format!(
            "layer boundary violations ({}):\n  {}",
            blocking.len(),
            blocking.join("\n  ")
        ));
    }
    println!(
        "layers: ok ({} workspace crates checked, {} warning violations remaining)",
        graph.workspace.len(),
        warnings
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_rules_enforce_strict_upward_dag() {
        assert!(Layer::L0.allows_dep(Layer::L0));
        assert!(!Layer::L0.allows_dep(Layer::L1));
        assert!(Layer::L1.allows_dep(Layer::L0));
        assert!(!Layer::L1.allows_dep(Layer::L1));
        assert!(Layer::L2.allows_dep(Layer::L0));
        assert!(Layer::L2.allows_dep(Layer::L1));
        assert!(!Layer::L2.allows_dep(Layer::L2));
        assert!(Layer::L3.allows_dep(Layer::L2));
        assert!(!Layer::L3.allows_dep(Layer::L3));
        assert!(Layer::L4.allows_dep(Layer::L3));
        assert!(!Layer::L4.allows_dep(Layer::Dev));
        assert!(Layer::Dev.allows_dep(Layer::L4));
    }

    #[test]
    fn only_the_named_production_and_development_edges_are_relaxed() {
        let mut crates = BTreeMap::new();
        crates.insert(
            "a".into(),
            CrateSpec {
                layer: Layer::L2,
                enforce: true,
                warn_dependencies: BTreeSet::new(),
            },
        );
        crates.insert(
            "b".into(),
            CrateSpec {
                layer: Layer::L2,
                enforce: true,
                warn_dependencies: BTreeSet::new(),
            },
        );
        crates.insert(
            "c".into(),
            CrateSpec {
                layer: Layer::L2,
                enforce: true,
                warn_dependencies: BTreeSet::from(["b".into()]),
            },
        );
        let config = LayerConfig {
            crates,
            allow_dev: vec![DevAllow {
                from: "a".into(),
                to: "b".into(),
                reason: "test".into(),
            }],
        };
        let workspace: BTreeSet<String> = ["a", "b", "c"].into_iter().map(String::from).collect();
        let edges = vec![
            Edge {
                from: "a".into(),
                to: "b".into(),
                is_dev: true,
            },
            Edge {
                from: "c".into(),
                to: "b".into(),
                is_dev: false,
            },
            Edge {
                from: "a".into(),
                to: "b".into(),
                is_dev: false,
            },
            Edge {
                from: "c".into(),
                to: "b".into(),
                is_dev: true,
            },
            Edge {
                from: "c".into(),
                to: "a".into(),
                is_dev: false,
            },
        ];
        let lines = BTreeMap::from([("a".into(), 100), ("b".into(), 200), ("c".into(), 300)]);
        let report = evaluate(&workspace, &edges, &lines, &config);
        assert!(report.unassigned.is_empty());
        assert_eq!(report.violations.len(), 4);
        assert_eq!(report.violations[0].from, "c");
        assert!(!report.violations[0].enforced);
        assert!(report.violations[1].enforced);
        assert!(report.violations[2].enforced);
        assert!(report.violations[3].enforced);
        assert_eq!(report.critical_lines, 600);
    }
}
