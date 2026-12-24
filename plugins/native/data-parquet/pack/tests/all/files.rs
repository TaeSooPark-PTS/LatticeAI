//! What `inspect` says about files of every kind, whole and broken.

use std::sync::Arc;

use arrow::array::{Date32Array, Int64Array, StringArray};
use data_parquet::testing::arrow_file;
use lattice_pack_sdk::PackResult;
use serde_json::json;

use crate::{batch, host, message, parquet, run};

#[test]
fn a_parquet_file_describes_itself() -> PackResult<()> {
    let long = "가".repeat(500);
    let table = batch(vec![
        (
            "n",
            Arc::new(Int64Array::from(vec![
                Some(5),
                Some(-2),
                None,
                None,
                Some(9),
            ])),
        ),
        (
            "s",
            Arc::new(StringArray::from(vec![
                Some("b"),
                Some("a"),
                None,
                None,
                Some(long.as_str()),
            ])),
        ),
        ("d", Arc::new(Date32Array::from(vec![0, 1, 2, 3, 19_723]))),
    ])?;
    let bytes = parquet(table, 2)?;
    let input = json!({"statistics": true, "sample_rows": 1});
    let output = run(&host("a.parquet", &bytes)?, "inspect", input)?;
    assert_eq!(output["format"], json!("parquet"));
    assert_eq!(output["rows"], json!(5));
    assert_eq!(output["sample"], json!([[5, "b", "1970-01-01"]]));
    let columns = &output["columns"];
    assert_eq!(columns[0]["type"], json!("int64"));
    let statistics = &columns[0]["statistics"];
    assert_eq!(
        json!([
            statistics["smallest"],
            statistics["largest"],
            statistics["nulls"]
        ]),
        json!([-2, 9, 2])
    );
    assert_eq!(columns[2]["statistics"]["largest"], json!("2024-01-01"));
    let form = &output["parquet"];
    assert_eq!(form["row_groups"], json!(3));
    assert_eq!(form["compression"], json!(["zstd"]));
    assert_eq!(form["page_index"], json!(true));
    Ok(())
}

#[test]
fn every_kind_of_file_is_recognized() -> PackResult<()> {
    let arrow = arrow_file(vec![("a", Arc::new(Int64Array::from(vec![1, 2])))])?;
    for (name, bytes, format, columns) in [
        (
            "a",
            arrow.as_slice(),
            "arrow",
            json!([{"name": "a", "type": "int64", "nullable": true}]),
        ),
        (
            "a.txt",
            b"\xef\xbb\xbfcode\tday\n007\t2024-01-02\n",
            "csv",
            json!([
                {"name": "code", "type": "string", "nullable": true},
                {"name": "day", "type": "date", "nullable": true},
            ]),
        ),
        (
            "a.log",
            b"[{\"a\": {\"b\": 1}}, {\"c\": [true]}]",
            "jsonl",
            json!([
                {"name": "a", "type": "struct<b: int64>", "nullable": true},
                {"name": "c", "type": "list<bool>", "nullable": true},
            ]),
        ),
    ] {
        let output = run(&host(name, bytes)?, "inspect", json!({}))?;
        assert_eq!(output["format"], json!(format));
        assert_eq!(output["columns"], columns);
        assert!(output["rows"].as_u64().is_some_and(|rows| rows > 0));
    }
    Ok(())
}

#[test]
fn types_can_be_set_and_bad_values_dropped() -> PackResult<()> {
    let text = b"id,amount\n1,\"1,200\"\n2,unknown\n3,-\n";
    let host = host("a.csv", text)?;
    let read = |on_error: &str| {
        json!({
            "read": {"types": {"id": "string", "amount": "decimal(10,1)"}, "null_values": ["-"], "on_error": on_error},
            "sample_rows": 5,
        })
    };
    let output = run(&host, "inspect", read("null"))?;
    assert_eq!(
        output["sample"],
        json!([["1", "1200.0"], ["2", null], ["3", null]])
    );
    assert_eq!(output["scan"]["values_lost"], json!(1));
    let got = message(run(&host, "inspect", read("fail")));
    assert!(got.contains("`amount` in row 2 is \"unknown\""), "{got}");
    Ok(())
}

#[test]
fn other_files_and_broken_ones_are_refused() -> PackResult<()> {
    let table = batch(vec![(
        "n",
        Arc::new(Int64Array::from_iter_values(0..5_000)),
    )])?;
    let whole = parquet(table, 1_000)?;
    for (bytes, expected) in [
        (&b"PK\x03\x04rest"[..], "a ZIP or Office file"),
        (b"%PDF-1.7", "a PDF"),
        (b"\x1f\x8b\x08\0", "gzip"),
        (b"", "is empty"),
        (b"PAR1", "a.bin"),
    ] {
        let got = message(run(&host("a.bin", bytes)?, "inspect", json!({})));
        assert!(got.contains(expected), "{got}");
    }
    let every = json!({"count_rows": true});
    for cut in (8..whole.len()).step_by(97) {
        assert!(run(&host("a", &whole[..cut])?, "query", every.clone()).is_err());
    }
    let mut accepted = 0;
    for at in (4..whole.len()).step_by(53) {
        let mut damaged = whole.clone();
        damaged[at] ^= 0x55;
        accepted += usize::from(run(&host("a", &damaged)?, "query", every.clone()).is_ok());
    }
    eprintln!("{accepted} changed bytes went unnoticed");
    Ok(())
}
