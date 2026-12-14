use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use lattice_agent::kernel::policy::ToolPolicy;
use lattice_harness_api::tool::{SideEffect, SurfaceProjection, ToolSurface};
use lattice_host::gateway::agent_bind::product_policy_table;
use lattice_host::harness_support::native::native_descriptor;
use lattice_host::harness_support::registry::EXCLUDED_NATIVE_TOOLS;
use lattice_platform_agent::toolsurface::mcp::{native_projection, skill_projection, NATIVE_TOOLS};
use serde_json::{json, Value};

const SNAPSHOT: &str = "fixtures/tool_surface_projection.json";
const UPDATE_ENV: &str = "LATTICE_UPDATE_TOOL_SURFACE_SNAPSHOT";

const HARNESS_STRICTER: [&str; 2] = ["computer_ui_inspect", "vision_analyze"];

fn agent_projection(name: &str, policy: &ToolPolicy) -> SurfaceProjection {
    let read_only = policy.risk == "read";
    let side_effect = match policy.risk.as_str() {
        "read" if policy.network => SideEffect::NetworkRead,
        "read" => SideEffect::None,
        "exec" => SideEffect::ProcessExec,
        _ => SideEffect::WorkspaceWrite,
    };
    SurfaceProjection {
        surface: ToolSurface::AgentLoop,
        name: name.to_string(),
        read_only,
        side_effect,
        requires_approval: !policy.auto_approve,
        open_world: policy.network,
    }
}

struct Surfaces {
    agent: BTreeMap<String, SurfaceProjection>,
    harness: BTreeMap<String, SurfaceProjection>,
    mcp: BTreeMap<String, SurfaceProjection>,
}

fn surfaces() -> Surfaces {
    let table = product_policy_table();
    let names: Vec<String> = table.tools.keys().cloned().collect();
    let agent = table
        .tools
        .iter()
        .map(|(name, policy)| (name.clone(), agent_projection(name, policy)))
        .collect();
    let harness = lattice_agent::tools::catalog::native_entries(&names)
        .into_iter()
        .filter(|entry| {
            entry.name != "final" && !EXCLUDED_NATIVE_TOOLS.contains(&entry.name.as_str())
        })
        .map(|entry| {
            let projection = native_descriptor(&entry).projection(ToolSurface::Harness);
            (entry.name, projection)
        })
        .collect();
    let mcp = NATIVE_TOOLS
        .iter()
        .map(|tool| (tool.name.to_string(), native_projection(tool.name)))
        .collect();
    Surfaces {
        agent,
        harness,
        mcp,
    }
}

fn row(projection: &SurfaceProjection) -> Value {
    json!({
        "read_only": projection.read_only,
        "side_effect": projection.side_effect,
        "requires_approval": projection.requires_approval,
        "open_world": projection.open_world,
    })
}

fn snapshot(surfaces: &Surfaces) -> Value {
    let names: BTreeSet<&String> = surfaces
        .agent
        .keys()
        .chain(surfaces.harness.keys())
        .chain(surfaces.mcp.keys())
        .collect();
    let parameters: BTreeMap<_, _> = lattice_agent::tools::catalog::native_entries(&[])
        .into_iter()
        .map(|entry| (entry.name.clone(), native_descriptor(&entry).parameters))
        .collect();
    let mut tools = serde_json::Map::new();
    for name in names {
        tools.insert(
            name.clone(),
            json!({
                "parameters": parameters.get(name),
                "mcp_parameters": NATIVE_TOOLS.iter().find(|tool| tool.name == name).map(|tool| tool.input_schema_value()),
                "agent_loop": surfaces.agent.get(name).map(row),
                "harness": surfaces.harness.get(name).map(row),
                "mcp": surfaces.mcp.get(name).map(row),
            }),
        );
    }
    json!({
        "schema": "lattice.tool_surface_projection.v1",
        "excluded_from_harness": EXCLUDED_NATIVE_TOOLS,
        "tools": tools,
    })
}

#[test]
fn the_mcp_surface_only_projects_tools_that_are_read_only_everywhere() {
    let surfaces = surfaces();
    assert!(!surfaces.mcp.is_empty());
    for (name, mcp) in &surfaces.mcp {
        assert!(
            mcp.read_only,
            "{name} is exposed over MCP but is not read-only"
        );
        let agent = surfaces
            .agent
            .get(name)
            .expect("MCP tool has an agent policy");
        assert!(agent.read_only, "{name} is writable in the agent loop");
        let harness = surfaces
            .harness
            .get(name)
            .expect("MCP tool is in the harness");
        assert!(harness.read_only, "{name} is writable in the harness");
        assert!(
            !mcp.grants_more_than(agent),
            "{name}: MCP grants more than the loop"
        );
        assert!(
            !mcp.grants_more_than(harness),
            "{name}: MCP grants more than the harness"
        );
        assert_eq!(mcp.requires_approval, agent.requires_approval, "{name}");
        assert_eq!(
            mcp.mcp_annotations(),
            json!({
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false,
            })
        );
    }
    let skill = skill_projection("skill.report");
    assert_eq!(skill.mcp_annotations()["readOnlyHint"], json!(false));
    assert!(skill.requires_approval);
}

#[test]
fn a_tool_read_only_on_the_harness_never_gains_write_access_in_the_agent_loop() {
    let surfaces = surfaces();
    let mut stricter = BTreeSet::new();
    for (name, harness) in &surfaces.harness {
        let Some(agent) = surfaces.agent.get(name) else {
            continue;
        };
        assert!(
            !agent.grants_more_than(harness) || HARNESS_STRICTER.contains(&name.as_str()),
            "{name}: the agent loop grants more than the harness ({agent:?} vs {harness:?})"
        );
        if harness.read_only {
            assert!(agent.read_only, "{name}");
        }
        if agent.read_only && !harness.read_only {
            stricter.insert(name.as_str());
        }
    }
    assert_eq!(stricter, HARNESS_STRICTER.into_iter().collect());
}

#[test]
fn only_read_only_tools_are_auto_approved_and_exec_tools_never_reach_the_harness() {
    let table = product_policy_table();
    let excluded: BTreeSet<&str> = EXCLUDED_NATIVE_TOOLS.into_iter().collect();
    let mut exec = BTreeSet::new();
    for (name, policy) in &table.tools {
        if policy.auto_approve {
            assert_eq!(policy.risk, "read", "{name} is auto-approved but writes");
        }
        if policy.risk == "exec" {
            exec.insert(name.as_str());
        }
    }
    assert_eq!(exec, excluded);
    let surfaces = surfaces();
    assert!(surfaces
        .harness
        .keys()
        .all(|name| !excluded.contains(name.as_str())));
}

#[test]
fn the_projection_matches_the_checked_in_snapshot() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(SNAPSHOT);
    let current = snapshot(&surfaces());
    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&current).expect("render")
    );
    if std::env::var(UPDATE_ENV).as_deref() == Ok("1") {
        std::fs::write(&path, &rendered).expect("write snapshot");
    }
    let stored = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert_eq!(
        stored, rendered,
        "tool surface projection changed; review the diff and rerun with {UPDATE_ENV}=1"
    );
}
