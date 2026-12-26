use lattice_agent::tools::native_readonly::{
    dispatch, is_readonly, ReadContext, ReadOutcome, READONLY_TOOLS,
};
use lattice_agent::tools::sandbox::Workspace;
use serde_json::{json, Map};

#[tokio::test]
async fn twenty_five_readonly_tools_run_natively_and_block_symlink_escape() {
    assert_eq!(READONLY_TOOLS.len(), 27);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    let outside = dir.path().join("outside");
    let brain = dir.path().join("brain");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(&brain).unwrap();
    std::fs::write(
        root.join("notes.md"),
        "# Architecture\nRust HNSW retrieval\n",
    )
    .unwrap();
    std::fs::write(
        root.join("page.html"),
        "<html><title>Test</title><body><p>Hello</p></body></html>",
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".lattice")).unwrap();
    std::fs::write(
        root.join(".lattice/todos.json"),
        r#"[{"content":"verify","done":false}]"#,
    )
    .unwrap();
    std::fs::write(outside.join("secret.txt"), "top-secret").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("escape.txt")).unwrap();

    let ctx = ReadContext {
        workspace: Workspace::new(&root).unwrap().with_confined(true),
        brain_dir: brain,
        user_email: Some("owner@lattice.test".into()),
        workspace_id: Some("personal".into()),
        formats: None,
        sources: None,
        code: Default::default(),
    };

    for (tool, args) in [
        ("list_dir", json!({"path": "."})),
        ("workspace_tree", json!({"max_depth": 2})),
        ("read_file", json!({"path": "notes.md"})),
        ("grep", json!({"pattern": "HNSW"})),
        ("search_files", json!({"query": "HNSW"})),
        ("todo_read", json!({})),
        ("inspect_html", json!({"path": "page.html"})),
        ("read_document", json!({"path": "notes.md"})),
        ("network_status", json!({})),
        ("desktop_bridge_status", json!({})),
    ] {
        assert!(is_readonly(tool));
        let map = args.as_object().cloned().unwrap_or_else(Map::new);
        let outcome = dispatch(&ctx, tool, &map)
            .await
            .unwrap_or_else(|e| panic!("{tool}: {e:?}"));
        assert!(
            matches!(outcome, ReadOutcome::Done(_)),
            "{tool} returned {outcome:?}"
        );
    }

    #[cfg(unix)]
    {
        let map = json!({"path": "escape.txt"}).as_object().cloned().unwrap();
        let err = dispatch(&ctx, "read_file", &map).await.unwrap_err();
        assert!(!err.to_string().is_empty());
    }
}
