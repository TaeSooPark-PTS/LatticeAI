use crate::sse::frame;
use axum::{body::Body, http::header, response::Response};
use lattice_search::ContextRequest;
use serde_json::{json, Value};

pub(super) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
}

pub(super) fn expansion(
    conn: &rusqlite::Connection,
    hits: &[Value],
    request: &ContextRequest,
) -> rusqlite::Result<Vec<Value>> {
    let seeds: Vec<_> = hits
        .iter()
        .filter_map(|v| v["node_id"].as_str().or(v["id"].as_str()))
        .filter(|id| valid_id(id))
        .take(256)
        .collect();
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    let workspace = request.workspace_id.as_deref().or_else(|| {
        request
            .viewer
            .as_ref()
            .map(|_| lattice_graph_store::DEFAULT_WORKSPACE_ID)
    });
    let allowed = lattice_graph_store::workspace_scope(workspace, request.viewer.as_deref());
    let (predicate, mut args) =
        lattice_graph_store::workspace_membership_sql(allowed.as_ref(), false)
            .unwrap_or_else(|| ("1".into(), vec![]));
    let marks = vec!["?"; seeds.len()].join(",");
    args.extend(seeds.iter().chain(&seeds).map(|s| s.to_string()));
    let mut q=conn.prepare(&format!("WITH visible AS (SELECT id FROM nodes_v2 WHERE superseded_by IS NULL AND ({predicate}))
 SELECT id,source,target,weight FROM edges_v2 WHERE superseded_by IS NULL AND source IN visible AND target IN visible AND (source IN ({marks}) OR target IN ({marks})) ORDER BY weight DESC,id LIMIT 256"))?;
    let rows = q.query_map(rusqlite::params_from_iter(args), |r| {
        let id: String = r.get(0)?;
        let from: String = r.get(1)?;
        let to: String = r.get(2)?;
        let score = r
            .get::<_, Option<f64>>(3)?
            .unwrap_or_default()
            .clamp(0., 1.);
        Ok((valid_id(&id) && valid_id(&from) && valid_id(&to))
            .then(|| json!({"id":id,"from":from,"to":to,"score":score,"hop":1})))
    })?;
    Ok(rows
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect())
}

pub(super) fn prepend(
    response: Response,
    snapshot: Option<&str>,
    run: &str,
    edges: Vec<Value>,
) -> Response {
    let Some(snapshot) = snapshot.filter(|_| {
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"))
    }) else {
        return response;
    };
    let event = frame(
        Some("retrieval_edges"),
        &json!({"run_id":run,"snapshot_id":snapshot,"seq":1,"edges":edges,"final":true}),
    );
    let (mut parts, body) = response.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    let mut first = Some(axum::body::Bytes::from(event));
    let mut stream = body.into_data_stream();
    let joined = futures_util::stream::poll_fn(move |cx| {
        use futures_core::Stream;
        if let Some(b) = first.take() {
            return std::task::Poll::Ready(Some(Ok(b)));
        }
        std::pin::Pin::new(&mut stream).poll_next(cx)
    });
    Response::from_parts(parts, Body::from_stream(joined))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expansion_only_includes_live_scoped_ids() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE nodes_v2(id TEXT,workspace_id TEXT,superseded_by TEXT);
        CREATE TABLE edges_v2(id TEXT,source TEXT,target TEXT,weight REAL,superseded_by TEXT);
        INSERT INTO nodes_v2 VALUES('a','one',NULL),('b','one',NULL),('c','two',NULL),('d','one','b');
        INSERT INTO edges_v2 VALUES('e1','a','b',0.92,NULL),('e2','c','a',1,NULL),('e3','a','d',1,NULL),('e4','a','b',1,'e1'),('/tmp/secret','a','b',1,NULL);").unwrap();
        let request = ContextRequest {
            workspace_id: Some("one".into()),
            ..Default::default()
        };
        let edges = expansion(&conn, &[json!({"id":"a","body":"private"})], &request).unwrap();
        assert_eq!(
            edges,
            vec![json!({"id":"e1","from":"a","to":"b","score":0.92,"hop":1})]
        );
        assert!(!valid_id("  "));
        assert!(!valid_id("bad\nvalue"));
    }
    #[tokio::test]
    async fn optional_trace_precedes_done() {
        for snapshot in [None, Some("snapshot-1")] {
            let response = prepend(
                crate::sse::stream_response(crate::sse::DONE, &[]),
                snapshot,
                "run",
                vec![],
            );
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let s = std::str::from_utf8(&bytes).unwrap();
            if snapshot.is_none() {
                assert_eq!(s, crate::sse::DONE)
            } else {
                assert!(s.starts_with("event: retrieval_edges\ndata: "));
                assert!(s.contains("\"edges\":[]"));
                assert!(s.ends_with(crate::sse::DONE));
            }
        }
    }
}
