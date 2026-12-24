use lattice_graph_store::cloud_budget::BudgetLedger;

#[test]
fn budget_reservations_and_actual_usage_survive_reopening_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("graph.sqlite");
    let key = "user@local|workspace";
    {
        let ledger = BudgetLedger::open(&db).unwrap();
        let (budget, reservation) = ledger.try_reserve(key, 37).unwrap();
        assert_eq!(reservation, 37);
        assert_eq!(budget.session_used, 37);
    }
    let ledger = BudgetLedger::open(&db).unwrap();
    assert_eq!(ledger.budget_for(key).unwrap().session_used, 37);
    assert_eq!(ledger.settle(key, 37, 22).unwrap().session_used, 22);
    let conn = rusqlite::Connection::open(db).unwrap();
    let row: (i64, i64, i64) = conn.query_row(
        "SELECT session_tokens, reserved_tokens, daily_tokens FROM cloud_budget_ledger WHERE scope_key=?1",
        [key], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(row, (22, 0, 22));
}
