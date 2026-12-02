use std::path::{Path, PathBuf};

use lattice_backends::pdf::{parse_with, PdfiumParser};
use lattice_harness_api::engine::EngineState;
use lattice_harness_api::perception::{DocumentParseOptions, DocumentParseRequest};
use pdfium_render::prelude::Pdfium;
use serde_json::Value;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pdf")
}

fn library() -> Option<PathBuf> {
    std::env::var_os("LATTICEAI_PDFIUM_LIBRARY")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

fn reference_rows(table: &Value) -> Vec<Vec<String>> {
    table
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            row.as_array()
                .into_iter()
                .flatten()
                .map(|cell| cell.as_str().unwrap_or("").to_string())
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn pdfium_matches_pdfplumber_text_and_tables() {
    let Some(_library) = library() else {
        eprintln!("LATTICEAI_PDFIUM_LIBRARY unset; PDF parity check skipped");
        return;
    };
    let dir = tempfile::tempdir().expect("dir");
    let parser = PdfiumParser::new(dir.path());
    let on = parser.engine().on().await.expect("pdfium on");
    assert_eq!(on.state, EngineState::Loaded);
    let pdfium = Pdfium::default();
    let mut compared_tables = 0;
    let mut compared_pages = 0;
    let mut names: Vec<PathBuf> = std::fs::read_dir(fixtures())
        .expect("fixtures")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "pdf"))
        .collect();
    names.sort();
    assert!(names.len() >= 3, "expected the PDF parity fixtures");
    for path in names {
        let reference: Value = serde_json::from_slice(
            &std::fs::read(path.with_extension("pdfplumber.json")).expect("reference"),
        )
        .expect("json");
        let parsed = parse_with(
            &pdfium,
            &DocumentParseRequest {
                filename: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                bytes: std::fs::read(&path).expect("pdf"),
                options: DocumentParseOptions {
                    include_layout: true,
                    include_chars: false,
                    max_pages: None,
                },
            },
        )
        .expect("parse");
        let name = path.display().to_string();
        for (key, field) in [
            ("Title", "title"),
            ("Author", "author"),
            ("Subject", "subject"),
        ] {
            assert_eq!(
                parsed.metadata.get(field).map(String::as_str),
                reference["metadata"][key].as_str(),
                "{name} metadata {key}"
            );
        }
        let pages = reference["pages"].as_array().expect("pages");
        assert_eq!(parsed.pages, Some(pages.len() as u32), "{name} page count");
        for (index, page) in pages.iter().enumerate() {
            let number = index as u32 + 1;
            let layout = &parsed.layout[index];
            assert_eq!(
                layout.text,
                page["text"].as_str().unwrap_or(""),
                "{name} page {number} text"
            );
            compared_pages += 1;
            let ours: Vec<Vec<Vec<String>>> = parsed
                .tables
                .iter()
                .filter(|table| table.page == number && table.ruled)
                .map(|table| table.rows.clone())
                .collect();
            let theirs: Vec<Vec<Vec<String>>> = page["tables"]
                .as_array()
                .into_iter()
                .flatten()
                .map(reference_rows)
                .collect();
            assert_eq!(ours, theirs, "{name} page {number} tables");
            compared_tables += theirs.len();
        }
    }
    eprintln!(
        "pdf parity: {compared_pages} pages and {compared_tables} tables identical to pdfplumber"
    );
    assert!(compared_tables >= 4);
    let off = parser.engine().off().await.expect("off");
    assert_eq!(off.state, EngineState::Unloaded);
}
