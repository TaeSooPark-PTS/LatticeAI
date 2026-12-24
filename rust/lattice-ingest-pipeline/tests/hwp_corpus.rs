mod support;

use lattice_ingest_pipeline::document_structure::{
    extract_document_structure, OCR_NEEDS_RECOGNITION,
};
use lattice_ingest_pipeline::parse::{
    native_parse_bytes, native_parse_bytes_full, parse_document_bytes, ParseError,
    COMPAT_CONTENT_CHARS, FULL_CONTENT_CHARS,
};
use serde_json::{json, Map, Value};
use support::{
    hwp, hwp_table, hwpx, hwpx_cell, hwpx_paragraph, hwpx_section, para_record, record, section,
    FLAG_COMPRESSED, FLAG_DISTRIBUTION, FLAG_ENCRYPTED,
};

const UNICODE_MIX: &str = "자모 각 · 漢字 契約書 · 이모지 😀📄 · 금액 1억 2천만 원";

fn full(name: &str, bytes: &[u8]) -> Map<String, Value> {
    native_parse_bytes_full(name, bytes)
        .expect("parse")
        .expect("supported")
}

fn compat(name: &str, bytes: &[u8]) -> Map<String, Value> {
    native_parse_bytes(name, bytes)
        .expect("parse")
        .expect("supported")
}

#[test]
fn compressed_multi_section_hwp_keeps_every_section_and_unicode_class() {
    let sections = vec![
        section(&["1장 총칙", UNICODE_MIX]),
        section(&["2장 견적", "단가 120만 원"]),
        section(&["3장 부칙"]),
    ];
    let raw_total: usize = sections.iter().map(Vec::len).sum();
    let parsed = full("quote.hwp", &hwp(FLAG_COMPRESSED, &sections));
    let content = parsed["content"].as_str().unwrap();
    for needle in [
        "1장 총칙",
        "각",
        "漢字 契約書",
        "😀📄",
        "단가 120만 원",
        "3장 부칙",
    ] {
        assert!(content.contains(needle), "missing {needle}");
    }
    assert!(content.find("1장").unwrap() < content.find("2장").unwrap());
    assert!(content.find("2장").unwrap() < content.find("3장").unwrap());
    assert_eq!(parsed["sections"], json!(3));
    assert_eq!(parsed["paragraphs"], json!(5));
    assert_eq!(parsed["expanded_bytes"], json!(raw_total));
    assert_eq!(parsed["damaged_sections"], json!(0));
    assert_eq!(parsed["extraction"], json!("complete"));
    assert_eq!(parsed["truncated"], json!(false));
    assert_eq!(parsed["char_limit"], json!(FULL_CONTENT_CHARS));
}

#[test]
fn uncompressed_hwp_reads_the_same_text_as_compressed() {
    let sections = vec![section(&["무압축 본문", UNICODE_MIX])];
    let plain = full("plain.hwp", &hwp(0, &sections));
    let packed = full("packed.hwp", &hwp(FLAG_COMPRESSED, &sections));
    assert_eq!(plain["content"], packed["content"]);
    assert_eq!(plain["expanded_bytes"], packed["expanded_bytes"]);
}

#[test]
fn protected_hwp_documents_are_reported_as_unsupported_not_as_damage() {
    let body = vec![section(&["비밀"])];
    for (flags, reason) in [
        (FLAG_COMPRESSED | FLAG_ENCRYPTED, "password-protected"),
        (FLAG_COMPRESSED | FLAG_DISTRIBUTION, "distribution-only"),
    ] {
        match native_parse_bytes_full("secret.hwp", &hwp(flags, &body)) {
            Err(ParseError::Unsupported(detail)) => assert!(detail.contains(reason), "{detail}"),
            other => panic!("expected unsupported, got {other:?}"),
        }
    }
}

#[test]
fn a_damaged_record_keeps_the_earlier_paragraphs_and_reports_partial_extraction() {
    let mut damaged = section(&["앞부분 문단", "두 번째 문단"]);
    let mut torn = record(67, &[0u8; 40]);
    torn.truncate(20);
    damaged.extend_from_slice(&torn);
    let parsed = full(
        "torn.hwp",
        &hwp(FLAG_COMPRESSED, &[damaged, section(&["다음 구역"])]),
    );
    let content = parsed["content"].as_str().unwrap();
    assert!(content.contains("앞부분 문단"));
    assert!(content.contains("두 번째 문단"));
    assert!(content.contains("다음 구역"));
    assert_eq!(parsed["damaged_sections"], json!(1));
    assert_eq!(parsed["extraction"], json!("partial"));
}

#[test]
fn a_broken_container_is_an_error_not_an_empty_document() {
    let mut bytes = hwp(FLAG_COMPRESSED, &[section(&["본문"])]);
    bytes[0] = 0;
    assert!(matches!(
        native_parse_bytes_full("broken.hwp", &bytes),
        Err(ParseError::Part(_))
    ));
    assert!(matches!(
        native_parse_bytes_full("empty.hwp", &hwp(FLAG_COMPRESSED, &[])),
        Err(ParseError::Part(_))
    ));
}

#[test]
fn hwp_compat_mode_truncates_exactly_at_the_documented_limit() {
    for (len, truncated) in [
        (COMPAT_CONTENT_CHARS - 1, false),
        (COMPAT_CONTENT_CHARS, false),
        (COMPAT_CONTENT_CHARS + 1, true),
    ] {
        let text: String = "가".repeat(len);
        let bytes = hwp(FLAG_COMPRESSED, &[para_record(&text)]);
        let parsed = compat("long.hwp", &bytes);
        assert_eq!(parsed["chars"], json!(len), "len {len}");
        assert_eq!(parsed["truncated"], json!(truncated), "len {len}");
        assert_eq!(parsed["char_limit"], json!(COMPAT_CONTENT_CHARS));
        assert_eq!(
            parsed["extraction"],
            json!(if truncated { "truncated" } else { "complete" })
        );
        let kept = parsed["content"].as_str().unwrap().chars().count();
        assert_eq!(kept, len.min(COMPAT_CONTENT_CHARS));
        let lifted = full("long.hwp", &bytes);
        assert_eq!(lifted["truncated"], json!(false));
        assert_eq!(lifted["content"].as_str().unwrap().chars().count(), len);
    }
}

fn quotation_table() -> String {
    let header = format!(
        "<hp:tr>{}{}</hp:tr>",
        hwpx_cell("품목", 0, 0, 1),
        hwpx_cell("금액(만 원)", 1, 0, 2)
    );
    let row = format!(
        "<hp:tr>{}{}{}</hp:tr>",
        hwpx_cell("서버", 0, 1, 1),
        hwpx_cell("1,200", 1, 1, 1),
        hwpx_cell("VAT 별도", 2, 1, 1)
    );
    let skipped = format!(
        "<hp:tr>{}{}</hp:tr>",
        hwpx_cell("스토리지", 0, 2, 1),
        hwpx_cell("비고 없음", 2, 2, 1)
    );
    format!("<hp:tbl>{header}{row}{skipped}</hp:tbl>")
}

#[test]
fn hwpx_merged_cells_keep_their_column_coordinates() {
    let sections = vec![
        hwpx_section(&format!(
            "{}{}",
            hwpx_paragraph("견적서 A"),
            quotation_table()
        )),
        hwpx_section(&hwpx_paragraph(UNICODE_MIX)),
    ];
    let parsed = full("quote.hwpx", &hwpx(&sections, &[]));
    assert_eq!(parsed["sections"], json!(2));
    assert_eq!(parsed["merged_cells"], json!(1));
    assert_eq!(parsed["extraction"], json!("complete"));
    let expanded: u64 = sections.iter().map(|xml| xml.len() as u64).sum();
    assert_eq!(parsed["expanded_bytes"], json!(expanded));
    let table = &parsed["tables"][0];
    assert_eq!(table["section"], json!(1));
    assert_eq!(
        table["rows"],
        json!([
            ["품목", "금액(만 원)", ""],
            ["서버", "1,200", "VAT 별도"],
            ["스토리지", "", "비고 없음"],
        ])
    );
    let content = parsed["content"].as_str().unwrap();
    assert!(content.contains("😀📄"));
    assert!(content.contains("漢字 契約書"));
}

#[test]
fn hwpx_table_provenance_reaches_every_structured_chunk() {
    let sections = vec![
        hwpx_section(&hwpx_paragraph("표지")),
        hwpx_section(&quotation_table()),
    ];
    let parsed = full("quote.hwpx", &hwpx(&sections, &[]));
    let text = parsed["content"].as_str().unwrap().to_string();
    let plan =
        extract_document_structure("quote.hwpx", "application/hwp+zip", &text, &parsed, None);
    assert!(!plan.table_chunks.is_empty());
    for chunk in &plan.table_chunks {
        assert_eq!(chunk.fields["section_number"], json!(2));
        assert_eq!(chunk.fields["table_index"], json!(1));
        assert_eq!(chunk.fields["strategy"], json!("table_structured"));
        assert!(chunk.fields["row_start"].as_u64().unwrap() >= 1);
    }
    assert!(plan.table_chunks[0].text.contains("금액(만 원)=1,200"));
    assert_eq!(plan.structure["section_count"], json!(2));
    assert_eq!(plan.structure["extraction"], json!("complete"));
    assert_eq!(plan.structure["truncated"], json!(false));
    assert_eq!(plan.structure["merged_cells"], json!(1));
}

#[test]
fn hwpx_protection_damage_and_limits_are_distinguished() {
    let protected = hwpx(
        &[hwpx_section(&hwpx_paragraph("비밀"))],
        &[(
            "META-INF/manifest.xml",
            b"<manifest><file-entry><encryption-data/></file-entry></manifest>",
        )],
    );
    assert!(matches!(
        native_parse_bytes_full("secret.hwpx", &protected),
        Err(ParseError::Unsupported(_))
    ));
    let plain_manifest = hwpx(
        &[hwpx_section(&hwpx_paragraph("공개"))],
        &[("META-INF/manifest.xml", b"<manifest/>")],
    );
    assert_eq!(full("open.hwpx", &plain_manifest)["paragraphs"], json!(1));
    let damaged = hwpx(&["<hs:sec><hp:p><hp:t>깨진".to_string()], &[]);
    assert!(native_parse_bytes_full("torn.hwpx", &damaged).is_err());
    let missing = hwpx(&[], &[("Contents/header.xml", b"<h/>")]);
    assert!(matches!(
        native_parse_bytes_full("nosection.hwpx", &missing),
        Err(ParseError::Part(_))
    ));
    for (len, truncated) in [
        (COMPAT_CONTENT_CHARS - 1, false),
        (COMPAT_CONTENT_CHARS, false),
        (COMPAT_CONTENT_CHARS + 1, true),
    ] {
        let body = hwpx_section(&hwpx_paragraph(&"나".repeat(len)));
        let parsed = compat("long.hwpx", &hwpx(&[body], &[]));
        assert_eq!(parsed["chars"], json!(len));
        assert_eq!(parsed["truncated"], json!(truncated));
    }
}

#[test]
fn scanned_pages_without_an_ocr_provider_stay_marked_for_recognition() {
    let mut extracted = Map::new();
    extracted.insert(
        "pages".into(),
        json!([
            {"page": 1, "text": "정정 견적서", "layer": "text"},
            {"page": 2, "text": "", "layer": "scanned"},
        ]),
    );
    let plan = extract_document_structure("fix.pdf", "application/pdf", "", &extracted, None);
    assert_eq!(plan.structure["ocr_pending_pages"], json!([2]));
    assert_eq!(plan.structure["ocr_applied"], json!(false));
    let scanned = plan
        .structure_nodes
        .iter()
        .find(|node| node.payload["page_number"] == json!(2))
        .unwrap();
    assert_eq!(scanned.payload["ocr_status"], json!(OCR_NEEDS_RECOGNITION));
    let readable = plan
        .structure_nodes
        .iter()
        .find(|node| node.payload["page_number"] == json!(1))
        .unwrap();
    assert!(readable.payload.get("ocr_status").is_none());
}

#[test]
fn studio_quotes_preserve_units_and_pdf_correction() {
    for (bytes, amount) in [
        (
            include_bytes!("../../../frontend/public/quotes/quote-A.hwpx").as_slice(),
            "1,200",
        ),
        (
            include_bytes!("../../../frontend/public/quotes/quote-B.hwpx").as_slice(),
            "11,500,000",
        ),
    ] {
        let parsed = full("quote.hwpx", bytes);
        assert_eq!(parsed["tables"][0]["rows"][1][1], amount);
        let plan =
            extract_document_structure("quote.hwpx", "application/hwp+zip", "", &parsed, None);
        assert_eq!(plan.table_chunks[0].fields["cell_range"], "R2C1:R2C2");
    }
    let correction = full(
        "quote.pdf",
        include_bytes!("../../../frontend/public/quotes/quote-A-correction.pdf"),
    );
    assert!(correction["pages"][0]["text"]
        .as_str()
        .expect("page")
        .contains("10,800,000"));
}

#[test]
fn full_text_limits_count_characters_in_both_formats() {
    for length in FULL_CONTENT_CHARS - 1..=FULL_CONTENT_CHARS + 1 {
        let text = "원".repeat(length);
        for (name, bytes) in [
            ("quote.hwp", hwp(FLAG_COMPRESSED, &[para_record(&text)])),
            (
                "quote.hwpx",
                hwpx(&[hwpx_section(&hwpx_paragraph(&text))], &[]),
            ),
        ] {
            let parsed = full(name, &bytes);
            assert_eq!(parsed["truncated"], length > FULL_CONTENT_CHARS);
            assert_eq!(
                parsed["content"].as_str().expect("text").chars().count(),
                length.min(FULL_CONTENT_CHARS)
            );
        }
    }
}

#[test]
fn hwp_tables_keep_merged_cells_captions_and_nesting() {
    let inner = hwp_table(3, "", &[(0, 0, 1, 1, "안쪽"), (0, 1, 1, 1, "표")], &[]);
    let cells = [
        (0, 0, 2, 1, "구분"),
        (0, 1, 1, 2, "매출"),
        (1, 1, 1, 1, "1분기"),
        (1, 2, 1, 1, "2분기"),
        (2, 0, 1, 1, "서울"),
        (2, 1, 1, 1, "10"),
        (2, 2, 1, 1, "20"),
    ];
    let mut body = para_record("앞 문단");
    body.extend(hwp_table(1, "표 1. 실적", &cells, &inner));
    body.extend(para_record("뒤 문단"));
    let parsed = parse_document_bytes("a.hwp", &hwp(FLAG_COMPRESSED, &[body]))
        .expect("parse")
        .expect("supported");
    assert!(parsed.table_issues.is_empty());
    let tables: Vec<_> = parsed
        .blocks
        .iter()
        .filter_map(|block| block.as_table())
        .collect();
    assert_eq!(tables.len(), 2);
    let places: Vec<_> = tables[0]
        .cells()
        .iter()
        .map(|cell| {
            (
                cell.row as u16,
                cell.col as u16,
                cell.row_span as u16,
                cell.col_span as u16,
                cell.text.as_str(),
            )
        })
        .collect();
    assert_eq!(places, cells);
    assert_eq!(tables[0].caption(), Some("표 1. 실적"));
    let parent = tables[1].source().parent.expect("nested");
    assert_eq!((parent.table, parent.row, parent.col), (0, 2, 2));
    let content = parsed.fields["content"].as_str().unwrap();
    assert!(content.starts_with("앞 문단") && content.ends_with("뒤 문단"));
}

#[test]
fn a_tab_with_its_settings_is_one_tab() {
    let mut payload: Vec<u8> = "가".encode_utf16().flat_map(u16::to_le_bytes).collect();
    payload.extend([9, 0, 0xA0, 0x0F, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 9, 0]);
    payload.extend("나".encode_utf16().flat_map(u16::to_le_bytes));
    let parsed = full("a.hwp", &hwp(0, &[record(67, &payload)]));
    assert_eq!(parsed["content"], json!("가\t나"));
}
