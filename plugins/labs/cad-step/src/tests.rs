use std::f64::consts::PI;

use crate::check::check;
use crate::solid::Model;
use crate::tree::{Built, Design};
use crate::{export, import};

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FLANGE: &str = include_str!("../pack/cases/flange.json");

fn design(text: &str) -> Fallible<Design> {
    Ok(serde_json::from_str(text)?)
}

fn volume(built: &Built) -> f64 {
    built.volumes.iter().flatten().sum()
}

/// Every built model closes and comes back from its file as the very same model.
fn sound(model: &Model) -> Fallible<Vec<Option<usize>>> {
    let (checks, parts) = check(model);
    assert!(checks.sound(), "{checks:?}");
    let (again, left) = import::read(export::write(model).as_bytes())?;
    assert!(left.is_empty());
    assert!(again == *model);
    Ok(parts.into_iter().map(|own| own.through).collect())
}

fn part(kind: &str, features: &str) -> Fallible<Design> {
    design(&format!(
        r#"{{"name":"a","parts":[{{"name":"p","kind":"{kind}","features":[{features}]}}]}}"#
    ))
}

#[test]
fn a_flange_follows_its_sizes() -> Fallible {
    let case: serde_json::Value = serde_json::from_str(FLANGE)?;
    let mut flange: Design = serde_json::from_value(case["input"]["design"].clone())?;
    for (outer, count) in [(40.0, 6.0), (55.5, 9.0)] {
        for own in &mut flange.parameters {
            match own.name.as_str() {
                "outer" => own.value = crate::formula::Scalar::Number(outer),
                "holes" => own.value = crate::formula::Scalar::Number(count),
                _ => {}
            }
        }
        let built = flange.build()?;
        let expected = PI
            * (outer * outer * 8.0 + 18.0f64.powi(2) * 17.0
                - 10.0f64.powi(2) * 25.0
                - count * 3.0f64.powi(2) * 8.0);
        assert!((volume(&built) - expected).abs() < 1e-9 * expected);
        assert_eq!(sound(&built.model)?, [Some(1 + count as usize)]);
        assert!(built.idle.is_empty());
    }
    Ok(())
}

#[test]
fn a_turned_part_with_a_groove_keeps_its_volume() -> Fallible {
    let built = part(
        "turned",
        r#"{"name":"body","shape":{"rectangle":{"at":[2,0],"size":[8,20]}}},
           {"name":"groove","work":"cut","shape":{"circle":{"at":[10,10],"radius":3}}}"#,
    )?
    .build()?;
    let half = PI * 9.0 / 2.0;
    let middle = 10.0 - 4.0 * 3.0 / (3.0 * PI);
    let expected = PI * (100.0 - 4.0) * 20.0 - 2.0 * PI * middle * half;
    assert!((volume(&built) - expected).abs() < 1e-9 * expected);
    assert_eq!(sound(&built.model)?, [Some(1)]);
    Ok(())
}

#[test]
fn a_cut_from_the_side_reaches_a_curved_outline() -> Fallible {
    let built = part(
        "stacked",
        r#"{"name":"base","shape":{"rectangle":{"at":[0,0],"size":[10,9]}},"from":0,"to":8},
           {"name":"bite","work":"cut","shape":{"circle":{"at":[11,4],"radius":2}},"from":3,"to":4},
           {"name":"beside","work":"cut","shape":{"circle":{"at":[-9,4],"radius":2}},"from":3,"to":4}"#,
    )?
    .build()?;
    let bite = 4.0 * (0.5f64).acos() - 3f64.sqrt();
    assert!((volume(&built) - (720.0 - bite)).abs() < 1e-9);
    assert_eq!(built.idle, [("p".to_owned(), "beside".to_owned())]);
    sound(&built.model)?;
    Ok(())
}

#[test]
fn a_part_may_fall_into_pieces_or_hold_a_hollow() -> Fallible {
    let block =
        r#"{"name":"block","shape":{"rectangle":{"at":[0,0],"size":[9,9]}},"from":0,"to":9}"#;
    let split = part(
        "stacked",
        &format!(
            r#"{block},{{"name":"cut","work":"cut","shape":{{"rectangle":{{"at":[4,-1],"size":[1,20]}}}},"from":-1,"to":10}}"#
        ),
    )?;
    assert_eq!(split.build()?.volumes, [[324.0, 324.0]]);
    let hollow = part(
        "stacked",
        &format!(
            r#"{block},{{"name":"room","work":"cut","shape":{{"circle":{{"at":[4,4],"radius":2}}}},"from":3,"to":5}}"#
        ),
    )?
    .build()?;
    assert_eq!(check(&hollow.model).1[0].hollows, 1);
    assert!((volume(&hollow) - (729.0 - 8.0 * PI)).abs() < 1e-9);
    sound(&hollow.model)?;
    Ok(())
}

#[test]
fn a_design_that_cannot_be_built_says_why() -> Fallible {
    let base = r#"{"name":"base","shape":{"rectangle":{"at":[0,0],"size":[4,4]}},"from":0,"to":4}"#;
    for (features, expected) in [
        (
            format!(
                r#"{base},{{"name":"next","shape":{{"rectangle":{{"at":[4,4],"size":[4,4]}}}},"from":0,"to":4}}"#
            ),
            "touch only along a line",
        ),
        (
            r#"{"name":"thin","shape":{"circle":{"at":[0,0],"radius":0}},"from":0,"to":4}"#.to_owned(),
            "thin",
        ),
        (
            r#"{"name":"flat","shape":{"circle":{"at":[0,0],"radius":1}},"from":4,"to":4}"#.to_owned(),
            "must lie above",
        ),
        (
            r#"{"name":"lost","shape":{"circle":{"at":[0,0],"radius":"wide / 2"}},"from":0,"to":4}"#
                .to_owned(),
            "there is no size “wide”",
        ),
    ] {
        let error = part("stacked", &features)?.build().err().ok_or("built")?;
        assert!(error.contains(expected), "{error}");
    }
    let round = design(
        r#"{"name":"a","parameters":[{"name":"a","value":"b"},{"name":"b","value":"a"}],"parts":[]}"#,
    )?;
    let error = round.build().err().ok_or("built")?;
    assert!(error.contains("depends on itself"), "{error}");
    Ok(())
}

#[test]
fn a_file_with_a_gap_is_found_out() -> Fallible {
    let base = r#"{"name":"base","shape":{"rectangle":{"at":[0,0],"size":[4,4]}},"from":0,"to":4}"#;
    let mut model = part("stacked", base)?.build()?.model;
    let mut moved = model.clone();
    moved.corners[0][0] += 0.01;
    assert_eq!(check(&moved).0.corners_beside, 1);
    model.bodies[0].shells[0].faces.pop();
    let (checks, parts) = check(&model);
    assert_eq!((checks.loose_edges, parts[0].through), (4, None));
    Ok(())
}

#[test]
fn outlines_of_lines_and_arcs_repeat_in_rows_and_rings() -> Fallible {
    let path = |scale: &str| {
        format!(
            r#"{{"path":{{"start":[{scale},0],"steps":[
                {{"line":{{"to":["{scale} + 4",0],"round":1}}}},
                {{"line":{{"to":["{scale} + 4",4]}}}},
                {{"arc":{{"through":["{scale} + 2",6],"to":[{scale},4]}}}}]}}}}"#
        )
    };
    let one = 16.0 - (1.0 - PI / 4.0) + 2.0 * PI;
    let row = format!(
        r#"{{"name":"row","shape":{},"from":0,"to":2,"repeat":[{{"row":{{"count":3,"step":[5,0]}}}}]}}"#,
        path("0")
    );
    let ring = format!(
        r#"{{"name":"ring","shape":{},"from":0,"to":2,
            "repeat":[{{"ring":{{"count":4,"around":[0,0]}}}}]}}"#,
        path("20")
    );
    for (feature, count) in [(row, 3), (ring, 4)] {
        let built = part("stacked", &feature)?.build()?;
        assert_eq!(built.volumes[0].len(), count);
        for volume in &built.volumes[0] {
            assert!((volume - 2.0 * one).abs() < 1e-9, "{volume}");
        }
        sound(&built.model)?;
    }
    Ok(())
}
