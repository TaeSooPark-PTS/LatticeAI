use cad_step::import;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, ErrorCode, Outcome, Pack, PackResult};
use serde_json::{json, Value};

use super::CadStep;

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FLANGE: &str = include_str!("../cases/flange.json");
const HOLLOWS: &[u8] = include_bytes!("../cases/two-hollows.step");

fn host(step: &[u8]) -> Fallible<MemoryHost> {
    Ok(MemoryHost::for_pack::<CadStep>()?.file("step", "own box.step", "model/step", step))
}

/// Runs an action the way the application does: only `add` gets the file.
fn run(host: &MemoryHost, action: &str, input: Value) -> PackResult<Outcome> {
    let mut request = host.request(action, input);
    if action != "add" {
        request.blobs.clear();
    }
    host.check_request(&request)?;
    let outcome = CadStep.invoke(host, &request)?;
    host.check_result(&request, &outcome)?;
    Ok(outcome)
}

fn flange() -> Fallible<Value> {
    let case: Value = serde_json::from_str(FLANGE)?;
    Ok(case["input"].clone())
}

fn step(outcome: &Outcome) -> Fallible<&[u8]> {
    match &outcome.files.first().ok_or("no file")?.content {
        Content::Inline(bytes) => Ok(&bytes.0),
        _ => Err("the file is elsewhere".into()),
    }
}

#[test]
fn a_design_is_changed_drawn_and_written() -> Fallible {
    let host = host(HOLLOWS)?;
    let saved = run(&host, "save", flange()?)?.output;
    assert_eq!(saved["id"], "design-1");
    let changes = json!({ "sizes": { "holes": 5, "outer": "30 + 15" }, "off": [[0, 1, true]] });
    let wanted = json!({ "id": "design-1", "changes": changes });
    let drawn = run(&host, "draw", wanted.clone())?.output;
    assert_eq!(drawn["tree"]["parameters"][0]["value"], 45.0);
    assert_eq!(drawn["tree"]["parts"][0]["features"][1]["off"], true);
    assert_eq!(drawn["facts"]["highest"], json!([45.0, 45.0, 8.0]));
    assert_eq!(drawn["facts"]["bodies"][0]["through"], 6);
    let counts: Vec<usize> = serde_json::from_value(drawn["counts"].clone())?;
    let places: Bytes = serde_json::from_value(drawn["places"].clone())?;
    assert_eq!(places.0.len(), counts.iter().sum::<usize>() * 12);

    let before = run(&host, "open", json!({ "id": "design-1" }))?.output;
    assert_eq!(before["facts"], saved["facts"]);
    let after = run(&host, "change", wanted)?.output;
    assert_eq!(after["facts"], drawn["facts"]);
    let written = run(&host, "export", json!({ "id": "design-1" }))?;
    assert_eq!(written.files[0].name, "Flange.step");
    let (model, _) = import::read(step(&written)?)?;
    assert_eq!(model.faces().count(), 16);
    Ok(())
}

#[test]
fn changes_that_do_not_fit_are_told_and_not_kept() -> Fallible {
    let host = host(HOLLOWS)?;
    run(&host, "save", flange()?)?;
    let wanted = json!({ "id": "design-1", "changes": { "sizes": { "thick": 0 } } });
    let drawn = run(&host, "draw", wanted.clone())?.output;
    assert!(drawn["problem"]
        .as_str()
        .is_some_and(|own| own.contains("plate")));
    let error = run(&host, "change", wanted).err().ok_or("changed")?;
    assert_eq!(error.code, ErrorCode::InvalidInput);
    let kept = run(&host, "open", json!({ "id": "design-1" }))?.output;
    assert_eq!(kept["design"]["parameters"][3]["value"], 8.0);
    let unknown = json!({ "id": "design-1", "changes": { "sizes": { "deep": 1 } } });
    assert!(run(&host, "change", unknown).is_err());
    Ok(())
}

#[test]
fn a_file_comes_back_with_the_very_same_shape() -> Fallible {
    let host = host(HOLLOWS)?;
    let added = run(&host, "add", json!({}))?.output;
    assert_eq!(added["facts"]["bodies"][0]["hollows"], 2);
    assert_eq!(
        (&added["editable"], &added["facts"]["sound"]),
        (&json!(false), &json!(true))
    );
    let id = json!({ "id": added["id"] });
    let written = run(&host, "export", id.clone())?;
    let (own, _) = import::read(HOLLOWS)?;
    let (again, _) = import::read(step(&written)?)?;
    assert!(own == again);
    assert_eq!(run(&host, "draw", id.clone())?.output["tree"], Value::Null);
    let changes = json!({ "id": added["id"], "changes": { "sizes": { "a": 1 } } });
    assert!(run(&host, "change", changes).is_err());
    run(&host, "forget", id)?;
    assert_eq!(run(&host, "list", json!({}))?.output["models"], json!([]));
    Ok(())
}

#[test]
fn files_that_are_not_step_are_refused() -> Fallible {
    let cut = &HOLLOWS[..HOLLOWS.len() / 2];
    for bytes in [&b"solid cube"[..], cut, b""] {
        let error = run(&host(bytes)?, "add", json!({})).err().ok_or("taken")?;
        assert_eq!(error.code, ErrorCode::InvalidInput, "{}", error.message);
    }
    Ok(())
}

const TABLE: &str = include_str!("../cases/table.json");

#[test]
fn parts_are_rounded_taken_away_and_put_together() -> Fallible {
    let host = host(HOLLOWS)?;
    let case: Value = serde_json::from_str(TABLE)?;
    let saved = run(&host, "save", case["input"].clone())?.output;
    assert_eq!(saved["facts"]["copies"], 5);
    let id = saved["id"].clone();
    let drawn = run(&host, "draw", json!({ "id": id }))?.output;
    let tree = &drawn["tree"];
    assert_eq!(tree["parts"][0]["minus"], json!(["hole"]));
    assert_eq!(tree["parts"][0]["rounds"][0]["name"], "edge");
    assert_eq!(tree["places"][1], "left front");
    assert_eq!(drawn["facts"]["highest"][2], 74.0);
    let plain = json!({ "id": id, "changes": { "rounds": [[0, 0, true]] } });
    let sharp = run(&host, "change", plain)?.output;
    let volume = |told: &Value| -> f64 {
        let all = told["facts"]["volumes"].as_array().into_iter().flatten();
        all.filter_map(Value::as_f64).sum()
    };
    let rim = 2.0 * (1.0 - std::f64::consts::PI / 4.0) * (120.0 + 60.0);
    let less = volume(&sharp) - volume(&saved);
    assert!((less - rim).abs() < 4.0, "{less} {rim}");
    let legs = 4.0 * 4.0 * 4.0 * 70.0;
    let board = 120.0 * 60.0 * 4.0 - std::f64::consts::PI * 9.0 * 4.0;
    assert!((volume(&sharp) - legs - board).abs() < 1e-6);
    let written = run(&host, "export", json!({ "id": id }))?;
    let (model, left) = import::read(step(&written)?)?;
    assert_eq!((model.name.as_str(), left.len()), ("Table", 0));
    assert_eq!((model.bodies.len(), model.copies()?.len()), (2, 5));
    let again = run(&host, "add", json!({}))?.output;
    assert_eq!(again["facts"]["copies"], 1);
    Ok(())
}
