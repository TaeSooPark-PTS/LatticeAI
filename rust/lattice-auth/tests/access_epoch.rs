use lattice_auth::{UserStore, Users};
use lattice_base::runtime::epoch;
use serde_json::{json, Map, Value};

fn user(role: &str, name: &str) -> Map<String, Value> {
    let mut record = Map::new();
    record.insert("role".into(), json!(role));
    record.insert("name".into(), json!(name));
    record
}

#[test]
fn only_a_change_of_rights_starts_a_new_policy_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let store = UserStore::new(dir.path());
    let mut users = Users::new();
    users.insert("a@b.com", user("admin", "Al"));
    users.insert("c@d.com", user("user", "Cy"));
    let mut seen = epoch::policy();
    let mut moved = |store: &UserStore, users: &Users| {
        store.save(users).unwrap();
        let now = epoch::policy();
        let moved = now != seen;
        seen = now;
        moved
    };
    assert!(moved(&store, &users));
    assert!(!moved(&store, &users));
    users.insert("c@d.com", user("user", "Cyrus"));
    assert!(!moved(&store, &users));
    users.insert("c@d.com", user("admin", "Cyrus"));
    assert!(moved(&store, &users));
    let mut disabled = user("admin", "Cyrus");
    disabled.insert("disabled".into(), json!(true));
    users.insert("c@d.com", disabled);
    assert!(moved(&store, &users));
    let mut remaining = Users::new();
    remaining.insert("a@b.com", user("admin", "Al"));
    assert!(moved(&store, &remaining));
}
