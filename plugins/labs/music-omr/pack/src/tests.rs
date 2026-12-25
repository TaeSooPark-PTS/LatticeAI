use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, ErrorCode, Outcome, Pack, PackResult};
use music_omr::page::Picture;
use serde_json::{json, Value};

use super::MusicOmr;

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FIRST: &[u8] = include_bytes!("../cases/minuet-1.png");

fn host(page: &[u8]) -> Fallible<MemoryHost> {
    Ok(MemoryHost::for_pack::<MusicOmr>()?.file("page", "Minuet in D.png", "image/png", page))
}

/// Runs an action the way the application does: only `read` gets the file.
fn run(host: &MemoryHost, action: &str, input: Value) -> PackResult<Outcome> {
    let mut request = host.request(action, input);
    if action != "read" {
        request.blobs.clear();
    }
    host.check_request(&request)?;
    let outcome = MusicOmr.invoke(host, &request)?;
    host.check_result(&request, &outcome)?;
    Ok(outcome)
}

#[test]
fn pages_are_read_shown_played_and_written() -> Fallible {
    let host = host(FIRST)?;
    let read = run(&host, "read", json!({}))?.output;
    assert_eq!(
        (&read["id"], &read["title"]),
        (&json!("piece-1"), &json!("Minuet in D"))
    );
    assert_eq!((&read["bars"], &read["notes"]), (&json!(7), &json!(32)));
    assert_eq!(read["doubts"], json!([]));
    let again = json!({ "id": "piece-1", "title": "Minuet" });
    let mut read = run(&host, "read", again)?.output;
    assert_eq!((&read["pages"], &read["bars"]), (&json!(2), &json!(14)));
    let file = read.as_object_mut().and_then(|own| own.remove("file"));
    assert_eq!(file, Some(json!({ "pages": 1, "last": 1, "empty": [] })));
    let other = run(&host, "read", json!({}))?.output;
    assert_eq!(other["id"], "piece-2");

    let listed = run(&host, "list", json!({}))?.output;
    assert_eq!(
        listed["pieces"][0],
        json!({ "id": "piece-1", "title": "Minuet", "pages": 2 })
    );
    assert_eq!(run(&host, "open", json!({ "id": "piece-1" }))?.output, read);

    let shown = run(&host, "show", json!({ "id": "piece-1", "page": 1 }))?.output;
    assert_eq!(shown["size"], json!([1300, 347]));
    assert_eq!(shown["heads"].as_array().map(Vec::len), Some(32));
    let picture: Bytes = serde_json::from_value(shown["picture"].clone())?;
    assert_eq!(Picture::open(&picture.0)?.wide, 1300);

    let heard = run(&host, "hear", json!({ "id": "piece-1" }))?.output;
    assert_eq!(heard["played"].as_array().map(Vec::len), Some(28));
    assert_eq!(heard["bars"][7]["page"], 1);
    assert_eq!(heard["sounds"][0][2], 69);

    let written = run(&host, "export", json!({ "id": "piece-1" }))?;
    let file = written.files.first().ok_or("no file")?;
    assert_eq!(file.name, "Minuet.musicxml");
    let Content::Inline(bytes) = &file.content else {
        return Err("the file is elsewhere".into());
    };
    let text = std::str::from_utf8(&bytes.0)?;
    assert_eq!(text.matches("<measure ").count(), 14);
    Ok(())
}

#[test]
fn the_pages_of_a_pdf_follow_each_other() -> Fallible {
    let paper = include_bytes!("../cases/minuets.pdf");
    let host =
        MemoryHost::for_pack::<MusicOmr>()?.file("page", "two.pdf", "application/pdf", paper);
    let read = run(&host, "read", json!({ "count": 3 }))?.output;
    assert_eq!(read["file"], json!({ "pages": 3, "last": 3, "empty": [1] }));
    assert_eq!((&read["pages"], &read["bars"]), (&json!(2), &json!(11)));
    assert_eq!(read["doubts"][0]["reasons"], json!(["short"]));
    assert_eq!(read["doubts"].as_array().map(Vec::len), Some(1));
    let cover = run(&host, "read", json!({})).map_err(|error| error.code);
    assert_eq!(cover.err(), Some(ErrorCode::InvalidInput));
    let beyond = run(&host, "read", json!({ "first": 4 })).map_err(|error| error.field);
    assert_eq!(beyond.err(), Some(Some("/first".to_owned())));
    Ok(())
}

#[test]
fn a_page_that_cannot_be_read_changes_nothing() -> Fallible {
    let good = host(FIRST)?;
    let missing = run(&good, "show", json!({ "id": "piece-9", "page": 0 }));
    assert_eq!(
        missing.map_err(|error| error.code),
        Err(ErrorCode::NotFound)
    );
    let blank = Picture {
        wide: 400,
        high: 300,
        grey: vec![255; 400 * 300],
    };
    let host = host(&blank.small(400)?)?;
    let failed = run(&host, "read", json!({}));
    assert_eq!(
        failed.map_err(|error| error.code),
        Err(ErrorCode::InvalidInput)
    );
    assert_eq!(
        run(&host, "list", json!({}))?.output,
        json!({ "pieces": [] })
    );
    Ok(())
}

#[test]
fn a_removed_piece_leaves_nothing() -> Fallible {
    let host = host(FIRST)?;
    run(&host, "read", json!({}))?;
    run(&host, "forget", json!({ "id": "piece-1" }))?;
    assert_eq!(
        run(&host, "list", json!({}))?.output,
        json!({ "pieces": [] })
    );
    let gone = run(&host, "open", json!({ "id": "piece-1" }));
    assert_eq!(gone.map_err(|error| error.code), Err(ErrorCode::NotFound));
    let request = host.request("list", json!({}));
    assert_eq!(
        MusicOmr.invoke(&host, &request)?.output,
        json!({ "pieces": [] })
    );
    Ok(())
}
