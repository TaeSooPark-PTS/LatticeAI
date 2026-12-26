use std::path::Path;
use std::time::Duration;

use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::llm_http::Provider;
use lattice_egress::{Method, Url};
use rusqlite::Connection;
use serde_json::{json, Value};
use tokio::net::TcpStream;

use super::doctor_repair::Request;
use super::{env, failure, print_json, usage, Args, Gateway, Result};

fn snapshots(conn: &Connection, db: &Path) -> rusqlite::Result<Value> {
    if !lattice_search::hnsw::snapshot::snapshot_table_exists(conn)? {
        return Ok(json!({"status": "absent", "count": 0}));
    }
    let found = lattice_search::hnsw::upkeep::damaged_snapshots(conn, db)?;
    let invalid = found.rows.len() + found.files.len();
    Ok(
        json!({"status": if invalid == 0 { "ok" } else { "invalid" },
        "count": found.checked, "invalid": invalid}),
    )
}

fn database() -> Value {
    let path = lattice_base::paths::graph_db_path();
    if !path.exists() {
        return json!({"status": "missing", "path": path});
    }
    let check = || -> std::result::Result<Value, Box<dyn std::error::Error>> {
        let conn = lattice_base::store::open_read_only(&path)?;
        let journal: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        let hnsw = snapshots(&conn, &path)?;
        let ok =
            journal.eq_ignore_ascii_case("wal") && integrity == "ok" && hnsw["status"] != "invalid";
        Ok(
            json!({"status": if ok { "ok" } else { "degraded" }, "path": path, "journal_mode": journal,
            "integrity": integrity, "hnsw_snapshots": hnsw}),
        )
    };
    check()
        .unwrap_or_else(|err| json!({"status": "error", "path": path, "detail": err.to_string()}))
}

async fn reachable(url: &Url) -> bool {
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
        return false;
    };
    tokio::time::timeout(
        Duration::from_secs(2),
        TcpStream::connect((host.trim_matches(['[', ']']), port)),
    )
    .await
    .is_ok_and(|result| result.is_ok())
}

fn on_this_machine(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let address = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>();
    host == "localhost" || address.is_ok_and(|address| address.is_loopback())
}

/// Whether a server elsewhere gives any answer, asked the way every request leaves.
async fn answers(url: &Url) -> bool {
    let client = HttpClientSpec::new(HttpPurpose::ModelProvider)
        .timeout(Duration::from_secs(2))
        .build();
    match client {
        Ok(client) => client
            .for_origin(url.as_str())
            .get(url.clone())
            .send()
            .await
            .is_ok(),
        Err(_) => false,
    }
}

async fn engine(provider: Option<String>, endpoint: Option<String>) -> Value {
    let Some(provider) = provider else {
        return json!({"status": "unconfigured"});
    };
    if matches!(provider.as_str(), "hash" | "none" | "disabled") {
        return json!({"provider": provider, "status": "no_service_required"});
    }
    let endpoint = endpoint.or_else(|| Provider::default_base_url(&provider).map(str::to_owned));
    let Some(url) = endpoint.as_deref().and_then(|value| Url::parse(value).ok()) else {
        return json!({"provider": provider, "status": "no_endpoint"});
    };
    let active = if on_this_machine(&url) {
        reachable(&url).await
    } else {
        answers(&url).await
    };
    json!({"provider": provider, "origin": url.origin().ascii_serialization(), "reachable": active})
}

async fn worker(gateway: &Gateway) -> Value {
    let request = |path| {
        gateway
            .request(Method::GET, path)
            .timeout(Duration::from_secs(3))
    };
    let status = match gateway.json(request("/host/status")).await {
        Ok(status) => Ok(status),
        Err(_) => gateway.json(request("/host/health")).await,
    };
    match status {
        Ok(status) => {
            let worker = status.get("worker").unwrap_or(&status);
            json!({"healthy": worker["healthy"], "running": worker["running"],
                "port": worker["port"], "supervised": worker["supervised"]})
        }
        Err(error) => json!({"status": "unavailable", "detail": error.1}),
    }
}

fn show(report: &Value, args: &Args) -> Result {
    if args.has("--json") {
        print_json(report);
    } else {
        println!("{}", serde_json::to_string_pretty(report).map_err(failure)?);
    }
    Ok(())
}

async fn on_store(gateway: &Gateway, request: Request, args: &Args) -> Result {
    if request.changes_the_store() && reachable(&gateway.origin).await {
        return Err(failure(
            "Lattice AI is running. Stop it before changing the knowledge graph from here",
        ));
    }
    let report = tokio::task::spawn_blocking(move || request.run())
        .await
        .map_err(failure)??;
    show(&report, args)?;
    if report["status"] == "degraded" {
        return Err(failure("the knowledge graph needs repair"));
    }
    Ok(())
}

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    if !args.positionals.is_empty() {
        return Err(usage("doctor takes no positional arguments"));
    }
    if let Some(request) = Request::read(args)? {
        return on_store(gateway, request, args).await;
    }
    let llm = env("LATTICEAI_LLM_PROVIDER");
    let llm_endpoint = env("LATTICEAI_LLM_BASE_URL").or_else(|| {
        let provider = llm.as_deref()?;
        if provider == "cloud" {
            env("LATTICEAI_CLOUD_BASE_URL").or_else(|| Some("https://api.openai.com".into()))
        } else {
            env(&format!("{}_BASE_URL", provider.to_ascii_uppercase()))
        }
    });
    let (database, gateway_open, worker, llm, embeddings) = tokio::join!(
        tokio::task::spawn_blocking(database),
        reachable(&gateway.origin),
        worker(gateway),
        engine(llm, llm_endpoint),
        engine(
            env("LATTICEAI_EMBEDDING_PROVIDER"),
            env("LATTICEAI_EMBEDDING_BASE_URL")
        ),
    );
    let database = database.map_err(failure)?;
    let report = json!({"sqlite": database, "gateway": {"origin": gateway.origin.as_str(), "port_open": gateway_open},
        "worker": worker, "llm": llm, "embeddings": embeddings});
    show(&report, args)?;
    if matches!(database["status"].as_str(), Some("error" | "degraded")) {
        return Err(failure(
            "SQLite or HNSW snapshot checks failed; `ltcai doctor --repair` shows what can be repaired",
        ));
    }
    Ok(())
}
