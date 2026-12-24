use lattice_graph_store::scenario_store::{
    list_scenarios, load_scenario, save_scenario, SavedScenario,
};
use lattice_knowledge::scenario::{Assumption, CostModel};
use lattice_text::numeric::Decimal;
use rusqlite::Connection;

type Scenario = SavedScenario<CostModel, Assumption>;

#[test]
fn scenarios_round_trip_and_stay_with_their_owner() {
    let conn = Connection::open_in_memory().expect("db");
    let model = CostModel {
        id: "A".into(),
        label: "A".into(),
        fixed: Decimal::from_int(100_000),
        per_unit: Decimal::from_int(1_000),
        currency: "KRW".into(),
        unit: "ea".into(),
        evidence: vec!["cell:a".into()],
    };
    let assumption = Assumption {
        name: "quantity".into(),
        value: Decimal::from_int(100),
        unit: "ea".into(),
    };
    let saved: Scenario =
        save_scenario(&conn, "personal", "me", "Q1", &[model], &[assumption]).expect("save");
    let loaded: Scenario = load_scenario(&conn, "personal", "me", &saved.scenario_id)
        .expect("load")
        .expect("found");
    assert_eq!(loaded, saved);
    assert!(
        load_scenario::<CostModel, Assumption>(&conn, "personal", "other", &saved.scenario_id)
            .expect("load")
            .is_none()
    );
    assert_eq!(
        list_scenarios::<CostModel, Assumption>(&conn, "personal", "me")
            .expect("list")
            .len(),
        1
    );
    assert!(
        save_scenario::<CostModel, Assumption>(&conn, "personal", "me", "empty", &[], &[]).is_err()
    );
}
