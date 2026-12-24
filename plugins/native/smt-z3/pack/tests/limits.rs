//! Hard questions end in time and are never answered with a guess.

use std::time::{Duration, Instant};

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};
use smt_z3_pack::SmtZ3;

/// More birds than places, which takes very long to refute.
fn birds(count: usize) -> Value {
    let birds: Vec<String> = (0..count).map(|n| format!("새{n}")).collect();
    let variables: Vec<Value> = birds
        .iter()
        .map(|bird| json!({"name": bird, "kind": "whole", "least": "1", "most": (count - 1).to_string()}))
        .collect();
    json!({"variables": variables,
           "rules": [{"name": "모두 다름", "rule": format!("distinct({})", birds.join(", "))}]})
}

#[test]
fn time_is_a_hard_limit() -> PackResult<()> {
    let mut input = birds(40);
    input["seconds"] = json!(2);
    let began = Instant::now();
    let done = MemoryHost::for_pack::<SmtZ3>()?.run::<SmtZ3>("check", input)?;
    eprintln!("{} after {:?}", done.output, began.elapsed());
    assert_eq!(done.output, json!({"result": "unknown", "reason": "time"}));
    assert!(began.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[test]
fn steps_are_the_same_every_time() -> PackResult<()> {
    let mut input = birds(40);
    input["max_steps"] = json!(20_000);
    let done = MemoryHost::for_pack::<SmtZ3>()?.run::<SmtZ3>("check", input)?;
    assert_eq!(done.output, json!({"result": "unknown", "reason": "steps"}));
    Ok(())
}

#[test]
fn a_cancelled_question_stops() -> PackResult<()> {
    let host = MemoryHost::for_pack::<SmtZ3>()?;
    host.cancel();
    let began = Instant::now();
    let mut input = birds(40);
    input["seconds"] = json!(60);
    match host.run::<SmtZ3>("check", input) {
        Err(error) => assert_eq!(error.code, ErrorCode::Cancelled),
        Ok(done) => panic!("{}", done.output),
    }
    assert!(began.elapsed() < Duration::from_secs(4));
    Ok(())
}
