use lattice_base::zone::Zone;
use lattice_egress::Method;
use serde_json::json;

use super::{body, clean, failure, print_json, usage, Args, Gateway, Result};

pub const USAGE: &str = "search <query> [--json] [--mode hybrid|keyword|vector|global] [--workspace <id>] [--type <type>] [--since <iso>] [--sort relevance|newest] [--limit <n>]";

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let query = args.positionals.join(" ");
    if query.trim().is_empty() {
        return Err(usage("missing search query"));
    }
    let mode = args.get("--mode").unwrap_or("hybrid");
    if !["hybrid", "keyword", "vector", "global"].contains(&mode) {
        return Err(usage(
            "--mode must be one of hybrid, keyword, vector, global",
        ));
    }
    let sort = args.get("--sort");
    if sort.is_some_and(|value| !["relevance", "newest"].contains(&value)) {
        return Err(usage("--sort must be one of relevance, newest"));
    }
    let limit = args
        .get("--limit")
        .unwrap_or("10")
        .parse::<u16>()
        .ok()
        .filter(|limit| (1..=100).contains(limit))
        .ok_or_else(|| usage("--limit must be a whole number from 1 to 100"))?;
    let workspace = args.get("--workspace").map(str::trim);
    let node_type = args.get("--type");
    let since = args.get("--since");

    if mode == "global" {
        if sort.is_some() || node_type.is_some() || since.is_some() {
            return Err(usage("global search supports --workspace and --limit"));
        }
        let mut payload = json!({"query": query});
        if let Some(workspace) = workspace {
            payload["workspace_id"] = json!(workspace);
        }
        if args.has("--limit") {
            payload["max_communities"] = json!(limit);
        }
        let result = gateway
            .json(body(
                gateway.request(Method::POST, "/api/search/global"),
                &payload,
            ))
            .await?;
        let answer = result["answer"]
            .as_str()
            .ok_or_else(|| failure("the gateway did not answer with Lattice AI search results"))?;
        if args.has("--json") {
            print_json(&result);
        } else {
            println!("{}", clean(answer));
        }
        return Ok(());
    }

    let path = format!("/api/search/{mode}");
    let mut request = gateway
        .request(Method::GET, &path)
        .query(&[("q", query.as_str())])
        .query(&[(
            "limit",
            if node_type.is_some() || workspace.is_some() {
                100
            } else {
                limit
            },
        )]);
    for (name, value) in [
        ("sort_by", sort),
        ("since", since),
        ("type", node_type),
        ("workspace_id", workspace),
    ] {
        if let Some(value) = value {
            request = request.query(&[(name, value)]);
        }
    }
    if let Some(workspace) = workspace {
        request = request.header("x-workspace-id", workspace);
    }
    let mut result = gateway.json(request).await.map_err(|error| {
        if error.1 == "the gateway did not answer with Lattice AI JSON" {
            failure("the gateway did not answer with Lattice AI search results")
        } else {
            error
        }
    })?;
    let matches = result["matches"]
        .as_array_mut()
        .ok_or_else(|| failure("the gateway did not answer with Lattice AI search results"))?;
    if let Some(node_type) = node_type {
        matches.retain(|item| {
            item["type"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case(node_type))
        });
    }
    if let Some(workspace) = workspace {
        matches.retain(|item| {
            item["workspace_id"]
                .as_str()
                .or_else(|| item["metadata"]["workspace_id"].as_str())
                .or_else(|| item["metadata"]["workspace"].as_str())
                == Some(workspace)
        });
    }
    matches.truncate(usize::from(limit));
    let empty = matches.is_empty();
    if args.has("--json") {
        if workspace.is_some() {
            print_json(
                &json!({"query": query, "mode": mode, "workspace_id": workspace, "sort_by": result["sort_by"], "matches": result["matches"]}),
            );
        } else {
            print_json(&result);
        }
    } else if empty {
        println!("No results.");
    } else {
        if let Some(sort) = result["sort_by"].as_str() {
            println!("Results sorted by {}", clean(sort));
        }
        for (index, item) in result["matches"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let title = item["title"]
                .as_str()
                .or_else(|| item["id"].as_str())
                .unwrap_or("(untitled)");
            let timestamp = ["updated_at", "created_at", "timestamp"]
                .into_iter()
                .find_map(|key| item[key].as_str())
                .unwrap_or("(no timestamp)");
            let kind = item["type"]
                .as_str()
                .map(|kind| format!(" [{}]", clean(kind)))
                .unwrap_or_default();
            let status = if item["status"] == "superseded" {
                " (superseded)"
            } else {
                ""
            };
            println!(
                "{:>2}. {}  {}{kind}{status}",
                index + 1,
                Zone::System
                    .wall_stamp(timestamp)
                    .unwrap_or_else(|| clean(timestamp))
                    .replace('T', " "),
                clean(title)
            );
            if let Some(summary) = item["summary"]
                .as_str()
                .filter(|summary| !summary.is_empty())
            {
                println!(
                    "    {}",
                    clean(summary).chars().take(240).collect::<String>()
                );
            }
        }
    }
    Ok(())
}
