use lattice_ingest::jobs::{tick, SchedulerConfig};
use rusqlite::{params, Connection};
use serde_json::json;

#[tokio::test]
async fn native_autoresume_replays_pending_content_and_checkpoints_the_graph_write() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("graph.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE ingestion_jobs (
            job_id TEXT PRIMARY KEY, status TEXT, total INTEGER, processed INTEGER, failed INTEGER,
            created_at TEXT, updated_at TEXT, items_json TEXT, done_indices_json TEXT,
            workspace_id TEXT, owner_email TEXT
        )",
    )
    .unwrap();
    let items = json!([
        {"title": "Already done", "text": "This content should not be replayed"},
        {"title": "Pending item", "text": "This content should be replayed", "source_uri": "/notes/pending.txt"},
    ]).to_string();
    conn.execute(
        "INSERT INTO ingestion_jobs VALUES ('job1','partial',2,1,1,'2026-11-29','2026-11-29',?1,'[0]','personal','user@local')",
        params![items],
    ).unwrap();

    let config = SchedulerConfig::new("http://127.0.0.1:1").with_db_path(&db);
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
    let jobs = tick::list_jobs(&client, &config).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].remaining(), 1);
    assert_eq!(
        tick::resume(&client, &config, "job1").await.unwrap(),
        "completed"
    );
    assert_eq!(
        tick::resume(&client, &config, "job1").await.unwrap(),
        "nothing_to_resume"
    );

    let checkpoint: (String, i64, String) = conn
        .query_row(
            "SELECT status, processed, done_indices_json FROM ingestion_jobs WHERE job_id='job1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(checkpoint, ("completed".into(), 2, "[0,1]".into()));
    let titles: Vec<String> = conn
        .prepare("SELECT title FROM nodes WHERE type='Document' AND title IN ('Already done','Pending item')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(titles, ["Pending item"]);
}
