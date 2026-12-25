use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::ErrorCode;
use serde_json::json;

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

use super::GeoContour;

fn host() -> Fallible<MemoryHost> {
    let hill = include_bytes!("../cases/hill.png");
    Ok(MemoryHost::for_pack::<GeoContour>()?.file("map", "hill.png", "image/png", hill))
}

#[test]
fn a_scan_becomes_lines_a_drawing_and_a_grid() -> Fallible {
    let host = host()?;
    let outcome = host.run::<GeoContour>("trace", json!({ "interval": 10 }))?;
    assert_eq!(outcome.output["crossings_left"], 0);
    assert_eq!(outcome.output["heights"]["label"], 3);
    let names: Vec<&str> = outcome
        .files
        .iter()
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(names, ["contours.geojson", "contours.svg", "elevation.asc"]);
    assert!(!host.reported_progress().is_empty());
    Ok(())
}

#[test]
fn a_cancelled_run_leaves_nothing() -> Fallible {
    let host = host()?;
    host.cancel();
    assert!(host
        .run::<GeoContour>("trace", json!({ "interval": 10 }))
        .is_err());
    Ok(())
}

#[test]
fn a_colour_needs_its_choice() -> Fallible {
    let answer = host()?.run::<GeoContour>("trace", json!({ "interval": 10, "colour": [1, 2, 3] }));
    assert_eq!(
        answer.err().map(|error| error.code),
        Some(ErrorCode::InvalidInput)
    );
    Ok(())
}
