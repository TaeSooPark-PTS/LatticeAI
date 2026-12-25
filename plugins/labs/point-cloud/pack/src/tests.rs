use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, Pack, PackResult};
use point_cloud::ply::Writer;
use point_cloud::tree::{lengthen, stride, unpack};
use point_cloud::Paint;
use serde_json::{json, Value};

use std::collections::HashSet;

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

use super::{Bytes, PointCloud};

/// A roof of `side` times `side` points over a field of class 2.
fn roof(side: u32) -> Vec<u8> {
    let mut writer = Writer::new(Paint::Colour, (side * side) as usize);
    for x in 0..side {
        for y in 0..side {
            let at = [
                f64::from(x) / 10.0,
                f64::from(y) / 10.0,
                f64::from(x.min(side - x)) / 20.0,
            ];
            let class = if x * 4 < side { 2 } else { 6 };
            writer.add(at, [200, (x % 256) as u8, 30, class]);
        }
    }
    writer.finish()
}

fn host(bytes: &[u8]) -> Fallible<MemoryHost> {
    Ok(MemoryHost::for_pack::<PointCloud>()?.file(
        "cloud",
        "roof.ply",
        "application/octet-stream",
        bytes,
    ))
}

/// Runs an action the way the application does: only `add` gets the file.
fn run(host: &MemoryHost, action: &str, input: Value) -> PackResult<Outcome> {
    let mut request = host.request(action, input);
    if action != "add" {
        request.blobs.clear();
    }
    host.check_request(&request)?;
    let outcome = PointCloud.invoke(host, &request)?;
    host.check_result(&request, &outcome)?;
    Ok(outcome)
}

/// The places of all points, in tenths, as the screen reads them from the tiles.
fn places(host: &MemoryHost, added: &Value) -> Fallible<HashSet<[i64; 2]>> {
    let id = &added["id"];
    let opened = run(host, "open", json!({ "id": id }))?.output;
    let tree: Bytes = serde_json::from_value(opened["tree"].clone())?;
    let nodes = lengthen(&tree.0).ok_or("no tree")?;
    let wanted: Vec<usize> = (0..nodes.len()).collect();
    let answer = run(host, "tiles", json!({ "id": id, "tiles": wanted }))?.output;
    let tiles = answer["tiles"].as_array().ok_or("no tiles")?;
    assert_eq!(tiles.len(), nodes.len());
    let step = added["facts"]["frame"]["step"].as_f64().ok_or("no step")?;
    let mut seen = HashSet::new();
    for (tile, node) in tiles.iter().zip(&nodes) {
        let points: Bytes = serde_json::from_value(tile["points"].clone())?;
        assert_eq!(points.0.len(), usize::from(node.count) * stride(node.level));
        for (at, _) in unpack(node, &points.0) {
            let place = [0, 1].map(|axis| 10.0 * f64::from(at[axis]) * step);
            let cell = place.map(f64::round);
            assert!((place[0] - cell[0]).abs() < 1e-4 && (place[1] - cell[1]).abs() < 1e-4);
            seen.insert(cell.map(|value| value as i64));
        }
    }
    Ok(seen)
}

fn text(value: &Value) -> Fallible<String> {
    Ok(value.as_str().ok_or("no text")?.to_owned())
}

#[test]
fn a_cloud_is_added_opened_and_read_tile_by_tile() -> Fallible {
    let host = host(&roof(200))?;
    let added = run(&host, "add", json!({}))?.output;
    assert_eq!(added["name"], "roof");
    assert_eq!(added["facts"]["kept"], 40_000);
    let again = run(&host, "add", json!({ "name": "other" }))?;
    assert_eq!(again.output, added);
    let clouds = run(&host, "list", json!({}))?.output;
    assert_eq!(clouds["clouds"], json!([added]));

    let seen = places(&host, &added)?;
    assert_eq!(seen.len(), 40_000);
    Ok(())
}

/// A LAS file keeps its own small steps, so its tiles lie deep in the tree.
#[test]
fn the_points_of_deep_tiles_keep_their_places() -> Fallible {
    let mut file = vec![0; 227];
    file[..4].copy_from_slice(b"LASF");
    file[24..26].copy_from_slice(&[1, 2]);
    file[94..96].copy_from_slice(&227_u16.to_le_bytes());
    file[96..100].copy_from_slice(&227_u32.to_le_bytes());
    file[105..107].copy_from_slice(&20_u16.to_le_bytes());
    file[107..111].copy_from_slice(&40_000_u32.to_le_bytes());
    for axis in 0..3 {
        file[131 + axis * 8..139 + axis * 8].copy_from_slice(&0.001_f64.to_le_bytes());
    }
    for x in 0..200_i32 {
        for y in 0..200_i32 {
            for value in [x * 100, y * 100, 0] {
                file.extend_from_slice(&value.to_le_bytes());
            }
            file.extend_from_slice(&[0; 8]);
        }
    }
    let host = host(&file)?;
    let added = run(&host, "add", json!({}))?.output;
    assert_eq!(places(&host, &added)?.len(), 40_000);
    Ok(())
}

#[test]
fn an_answer_holds_only_as_many_tiles_as_fit() -> Fallible {
    let host = host(&roof(600))?;
    let added = run(&host, "add", json!({}))?.output;
    let count = added["tiles"].as_u64().ok_or("no tiles")?;
    let wanted: Vec<u64> = (0..count).collect();
    let answer = run(
        &host,
        "tiles",
        json!({ "id": added["id"], "tiles": wanted }),
    )?
    .output;
    let given = answer["tiles"].as_array().ok_or("no tiles")?.len() as u64;
    assert!(given > 0 && given < count, "{given} of {count}");
    let beyond = run(
        &host,
        "tiles",
        json!({ "id": added["id"], "tiles": [count] }),
    );
    assert_eq!(
        beyond.err().map(|error| error.code),
        Some(ErrorCode::InvalidInput)
    );
    Ok(())
}

#[test]
fn a_part_can_be_cut_out_and_added_again() -> Fallible {
    let host = host(&roof(200))?;
    let id = run(&host, "add", json!({}))?.output["id"].clone();
    let part = run(
        &host,
        "crop",
        json!({ "id": id, "lowest": [0, 0, -1], "highest": [9.95, 4.95, 99] }),
    )?;
    assert_eq!(part.output, json!({ "points": 5_000, "of": 40_000 }));
    let Content::Inline(bytes) = &part.files[0].content else {
        return Err("the part is not in the answer".into());
    };
    let second = self::host(&bytes.0)?;
    let added = run(&second, "add", json!({}))?.output;
    assert_eq!(added["facts"]["points"], 5_000);
    let high = added["facts"]["highest"][0].as_f64().ok_or("no place")?;
    assert!((high - 9.9).abs() < 1e-4, "{high}");
    let field = run(
        &host,
        "crop",
        json!({ "id": id, "lowest": [0, 0, -1], "highest": [99, 99, 99], "classes": [2] }),
    )?;
    assert_eq!(field.output["points"], 10_000);
    let upside = run(
        &host,
        "crop",
        json!({ "id": id, "lowest": [1, 0, 0], "highest": [0, 1, 1] }),
    );
    assert!(upside.is_err());
    Ok(())
}

#[test]
fn a_forgotten_cloud_leaves_nothing() -> Fallible {
    let host = host(&roof(200))?;
    let id = text(&run(&host, "add", json!({}))?.output["id"])?;
    assert!(host.stored(&format!("tile/{id}/000000")).is_some());
    run(&host, "forget", json!({ "id": id }))?;
    assert!(host.stored(&format!("tile/{id}/000000")).is_none());
    assert!(host.stored(&format!("cloud/{id}")).is_none());
    let gone = run(&host, "open", json!({ "id": id }));
    assert_eq!(
        gone.err().map(|error| error.code),
        Some(ErrorCode::NotFound)
    );
    Ok(())
}

#[test]
fn a_run_that_fails_or_stops_leaves_no_tiles() -> Fallible {
    let mut bytes = roof(200);
    bytes.truncate(bytes.len() - 5);
    let host = host(&bytes)?
        .record("unfinished/abc", b"")
        .record("tile/abc/000000", b"left over");
    let failed = run(&host, "add", json!({}));
    assert_eq!(
        failed.err().map(|error| error.code),
        Some(ErrorCode::InvalidInput)
    );
    assert!(host.stored("tile/abc/000000").is_none());
    assert!(host.stored("unfinished/abc").is_none());
    let clouds = run(&host, "list", json!({}))?.output;
    assert_eq!(clouds, json!({ "clouds": [] }));
    host.cancel();
    assert!(run(&host, "add", json!({})).is_err());
    Ok(())
}
