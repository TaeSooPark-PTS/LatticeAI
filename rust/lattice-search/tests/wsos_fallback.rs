use std::sync::Arc;

use lattice_base::store::Store;
use lattice_search::state::wsos::{load, memories, mutate_state, save_state};
use serde_json::{json, Value};

fn store(dir: &std::path::Path) -> Arc<Store> {
    Arc::new(Store::open(&dir.join("knowledge_graph.sqlite")).expect("store"))
}

#[test]
fn concurrent_fallback_mutations_lose_no_update() {
    let dir = tempfile::tempdir().unwrap();
    let shared = store(dir.path());
    let handles: Vec<_> = (0..8)
        .map(|thread| {
            let shared = Arc::clone(&shared);
            let data_dir = dir.path().to_path_buf();
            std::thread::spawn(move || {
                for index in 0..10 {
                    mutate_state(None, &shared, &data_dir, |state| {
                        let mut rows = memories(state);
                        rows.push(json!({"id": format!("m{thread}-{index}")}));
                        state["memories"] = Value::Array(rows);
                    })
                    .expect("mutate");
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let state = load(&shared, dir.path());
    assert_eq!(memories(&state).len(), 80);
    let mirror: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("workspace_os.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(memories(&mirror).len(), 80);
}

#[test]
fn a_failed_json_mirror_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let shared = store(dir.path());
    std::fs::create_dir(dir.path().join("workspace_os.json")).unwrap();
    let error = save_state(None, &shared, dir.path(), &json!({"memories": []})).unwrap_err();
    assert!(error.to_string().contains("mirror"), "{error}");
    std::fs::remove_dir(dir.path().join("workspace_os.json")).unwrap();
    assert!(load(&shared, dir.path()).as_object().unwrap().is_empty());
    save_state(
        None,
        &shared,
        dir.path(),
        &json!({"memories": [{"id": "retry"}]}),
    )
    .unwrap();
    assert_eq!(memories(&load(&shared, dir.path())).len(), 1);
}
