use std::io::{Cursor, Write};
use std::sync::Arc;

use lattice_base::store::Store;
use lattice_store_api::graph::IngestContentRequest;
use zip::write::SimpleFileOptions;

use super::*;

const FIRST: &str = "제1조(목적) 이 규칙은 휴가의 절차를 정한다.\n제2조(정의) 이 규칙에서 쓰는 말의 뜻은 다음과 같다.\n1. \"휴가\"란 쉬는 날을 말한다.\n2. \"직원\"이란 회사에 고용된 사람을 말한다.\n제3조(신청) ① 직원은 3일 전까지 신청한다.\n② 제1항의 신청은 서면으로 한다.\n";
const SECOND: &str = "제1조(목적) 이 규칙은 휴가의 절차를 정한다.\n제2조(정의) 이 규칙에서 쓰는 말의 뜻은 다음과 같다.\n1. \"휴가\"란 쉬는 날을 말한다.\n제3조(신청) ① 직원은 5일 전까지 신청한다.\n② 제1항의 신청은 서면으로 한다.\n제4조(승인) 부서장이 승인한다.\n";

fn writer() -> (tempfile::TempDir, GraphWriter) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(Store::open(&dir.path().join("knowledge_graph.sqlite")).expect("store"));
    let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("writer");
    (dir, writer)
}

fn ingest(writer: &GraphWriter, title: &str, text: &str) -> (String, StoredParts) {
    let outcome = writer
        .ingest_content_superseding(&IngestContentRequest {
            source_type: "note".into(),
            title: title.into(),
            text: text.into(),
            source_uri: Some(format!("/rules/{title}")),
            node_type: Some("Document".into()),
            workspace_id: Some("personal".into()),
            ..Default::default()
        })
        .expect("ingest");
    let stored = store(
        writer,
        &outcome.node_id,
        title,
        text,
        &DocumentParts::read(title, text.as_bytes(), text, &[]),
        OverlayScope::new(None, Some("personal")),
    )
    .expect("store");
    (outcome.node_id, stored)
}

fn rows(writer: &GraphWriter, sql: &str) -> Vec<String> {
    writer
        .store()
        .with_read_conn(|conn| {
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<Result<Vec<String>, _>>()?)
        })
        .expect("rows")
}

#[test]
fn clauses_become_a_tree_and_a_new_revision_is_compared_clause_by_clause() {
    let (_dir, writer) = writer();
    let (first, stored) = ingest(&writer, "휴가 규칙.txt", FIRST);
    assert_eq!(stored.clauses, 7);
    assert_eq!(stored.revision, ClauseRevision::default());
    assert_eq!(
        rows(
            &writer,
            "SELECT p.title FROM edges e JOIN nodes c ON c.id = e.from_node \
             JOIN nodes p ON p.id = e.to_node \
             WHERE e.type = 'PART_OF' AND c.title = '휴가 규칙 제2조제1호'",
        ),
        ["휴가 규칙 제2조 (정의)"]
    );
    assert_eq!(
        rows(
            &writer,
            "SELECT t.title FROM edges e JOIN nodes c ON c.id = e.from_node \
             JOIN nodes t ON t.id = e.to_node \
             WHERE e.type = 'REFERENCES' AND c.title = '휴가 규칙 제3조제2항'",
        ),
        ["휴가 규칙 제3조제1항"]
    );

    let (second, stored) = ingest(&writer, "휴가 규칙.txt", SECOND);
    assert_ne!(first, second);
    assert_eq!(
        stored.revision,
        ClauseRevision {
            unchanged: 5,
            amended: 1,
            added: 1,
            removed: 1,
            uncertain: 0,
        }
    );
    assert_eq!(
        rows(
            &writer,
            "SELECT o.title || '|' || json_extract(e.metadata_json, '$.change') FROM edges e \
             JOIN nodes o ON o.id = e.to_node WHERE e.type = 'SUPERSEDES' \
             AND o.type = 'LegalClause' \
             AND json_extract(e.metadata_json, '$.change') <> 'unchanged' ORDER BY o.title",
        ),
        [
            "휴가 규칙 제2조제2호|removed",
            "휴가 규칙 제3조제1항|amended"
        ]
    );

    let (back, stored) = ingest(&writer, "휴가 규칙.txt", FIRST);
    assert_eq!(back, first);
    assert_eq!((stored.revision.amended, stored.revision.removed), (1, 1));
    let hidden = rows(
        &writer,
        &format!(
            "SELECT e.id FROM edges e JOIN nodes o ON o.id = e.to_node \
             WHERE e.type = 'SUPERSEDES' AND o.type = 'LegalClause' \
             AND json_extract(o.metadata_json, '$.source_node') = '{first}'"
        ),
    );
    assert!(hidden.is_empty(), "the text in force must not stay hidden");
}

#[test]
fn a_clause_with_a_doubtful_number_is_not_compared() {
    let (_dir, writer) = writer();
    ingest(
        &writer,
        "a.txt",
        "제1조(목적) 가.\n제3조(신청) 나.\n제3조(신청) 다.\n",
    );
    let (_, stored) = ingest(&writer, "a.txt", "제1조(목적) 가.\n제2조(신청) 라.\n");
    assert!(stored.revision.uncertain >= 1, "{:?}", stored.revision);
    assert_eq!(stored.revision.amended, 0);
}

#[test]
fn formulas_are_stored_with_their_symbols_and_replaced_by_the_next_revision() {
    let (_dir, writer) = writer();
    let (_, stored) = ingest(
        &writer,
        "energy.md",
        "The energy is $E=mc^2$, where $m$ is the mass.\n\nIt costs $5.\n",
    );
    assert_eq!(stored.formulas, 2);
    assert_eq!(
        rows(
            &writer,
            "SELECT json_extract(metadata_json, '$.source') || '|' || summary FROM nodes \
             WHERE type = 'Formula' ORDER BY json_extract(metadata_json, '$.index')",
        ),
        ["$E=mc^2$|m: mass", "$m$|m: mass"]
    );
    ingest(&writer, "energy.md", "Nothing is left of the formulas.\n");
    assert_eq!(
        rows(
            &writer,
            "SELECT json_extract(e.metadata_json, '$.change') FROM edges e JOIN nodes o \
             ON o.id = e.to_node WHERE e.type = 'SUPERSEDES' AND o.type = 'Formula'",
        ),
        ["replaced", "replaced"]
    );
}

#[test]
fn an_ordinary_text_gets_no_parts() {
    let (_dir, writer) = writer();
    let (_, stored) = ingest(
        &writer,
        "notes.md",
        "# Plan\n\n1. Buy milk\n2. Call the bank\n\nSee section 3.\n",
    );
    assert_eq!(stored, StoredParts::default());
    assert_eq!(stored.as_json(), None);
}

fn workbook(formula: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let sheet = format!(
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"A1\"><f>{formula}</f><v>1</v></c><c r=\"B1\"><f>A1</f><v>1</v></c></row></sheetData></worksheet>"
    );
    for (name, body) in [
        ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>".to_string()),
        ("_rels/.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>".to_string()),
        ("xl/workbook.xml", "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"r1\"/></sheets></workbook>".to_string()),
        ("xl/_rels/workbook.xml.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>".to_string()),
        ("xl/worksheets/sheet1.xml", sheet),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).expect("entry");
        zip.write_all(body.as_bytes()).expect("body");
    }
    zip.finish().expect("zip").into_inner()
}

#[test]
fn a_workbook_is_audited_and_an_unreadable_one_is_not_called_clean() {
    let audit = audit_summary("budget.xlsx", &workbook("B1")).expect("audit");
    assert_eq!(audit["status"], "audited");
    assert_eq!(audit["errors"], 1);
    assert_eq!(audit["findings"][0]["kind"], "circular_reference");
    let broken = audit_summary("budget.xlsx", b"PK not a workbook").expect("answer");
    assert_eq!(broken["status"], "unread");
    assert_eq!(audit_summary("budget.pdf", b""), None);
}
