use lattice_ingest_pipeline::parse::{native_parse_bytes, pdf};
use lattice_render::{render_docx, render_pdf, render_pptx, render_xlsx, Cell, DocSection, Slide};

#[test]
fn docx_round_trips_title_paragraphs_and_sections() {
    let bytes = render_docx(
        "Report & notes",
        "First line.\n둘째 줄 <검토>",
        &[DocSection {
            heading: "Evidence".into(),
            body: "안내".into(),
        }],
    )
    .unwrap();
    let document = native_parse_bytes("report.docx", &bytes).unwrap().unwrap();
    let text = document["content"].as_str().unwrap();
    for expected in [
        "Report & notes",
        "First line.",
        "둘째 줄 <검토>",
        "Evidence",
        "안내",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn xlsx_round_trips_cells_without_interpreting_formula_text() {
    let rows = [
        vec![
            Cell::Text("Revenue & cost".into()),
            Cell::Number(12.5),
            Cell::Empty,
        ],
        vec![
            Cell::Text("Revenue & cost".into()),
            Cell::Text("=1+2".into()),
        ],
    ];
    let bytes = render_xlsx("Budget/[draft]", &rows).unwrap();
    let sheet = native_parse_bytes("book.xlsx", &bytes).unwrap().unwrap();
    let text = sheet["content"].as_str().unwrap();
    for expected in ["Budget__draft_", "Revenue & cost", "12.5", "=1+2"] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn pptx_round_trips_title_and_bullets_in_slide_order() {
    let bytes = render_pptx(
        "Plan <2026>",
        &[Slide {
            title: "둘째 장".into(),
            bullets: vec!["First & second".into(), "Next".into()],
        }],
    )
    .unwrap();
    let deck = native_parse_bytes("plan.pptx", &bytes).unwrap().unwrap();
    assert_eq!(deck["slides"], 2);
    let text = deck["content"].as_str().unwrap();
    assert!(
        text.find("Plan <2026>").unwrap() < text.find("둘째 장").unwrap(),
        "{text}"
    );
    assert!(
        text.contains("First & second") && text.contains("Next"),
        "{text}"
    );
}

#[test]
fn pdf_round_trips_multipage_text_and_has_optional_unicode_mapping() {
    let body = "One line with several words.\n".repeat(120);
    let bytes = render_pdf("Notes", &body).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let parsed = pdf::parse(&bytes).unwrap();
    assert!(parsed.pages.len() > 2);
    assert!(!parsed.needs_ocr_fallback);
    assert_eq!(
        parsed.text.matches("One line with several words.").count(),
        120
    );

    let bytes = render_pdf("한글", "분기 계획").unwrap();
    let parsed = pdf::parse(&bytes).unwrap();
    if bytes
        .windows(b"/ToUnicode".len())
        .any(|window| window == b"/ToUnicode")
    {
        assert_eq!(parsed.text, "한글\n\n분기 계획");
    } else {
        assert_eq!(parsed.text, "??\n\n?? ??");
    }
}

fn zip_part(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut out = String::new();
    file.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn workbook_keeps_scenario_and_evidence_sheets_with_exact_fixed_point_values() {
    use lattice_render::{evidence_sheet, render_workbook, EvidenceRow, Sheet};
    let scenario = Sheet::new(
        "Scenario",
        vec![
            vec![
                Cell::Text("Vendor".into()),
                Cell::Text("Cost at 100".into()),
            ],
            vec![
                Cell::Text("A".into()),
                Cell::Fixed {
                    fixed: "200000.10".into(),
                },
            ],
            vec![
                Cell::Text("B".into()),
                Cell::Fixed {
                    fixed: "-0.333".into(),
                },
            ],
        ],
    );
    let duplicate = Sheet::new("scenario", vec![vec![Cell::Number(1.0)]]);
    let evidence = evidence_sheet(&[EvidenceRow {
        cell: "Scenario!B2".into(),
        source: "quote.xlsx#Sheet1!C4".into(),
        quote: "단가 1,000원".into(),
        formula: "100000 + 1000 × 100".into(),
    }]);
    let bytes = render_workbook(&[scenario, duplicate, evidence]).unwrap();
    let workbook = zip_part(&bytes, "xl/workbook.xml");
    for name in [
        r#"name="Scenario""#,
        r#"name="scenario (2)""#,
        r#"name="Evidence""#,
    ] {
        assert!(workbook.contains(name), "{workbook}");
    }
    let first = zip_part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(first.contains(r#"<v>200000.10</v>"#), "{first}");
    assert!(first.contains(r#"s="3""#), "{first}");
    assert!(first.contains(r#"<v>-0.333</v>"#), "{first}");
    let styles = zip_part(&bytes, "xl/styles.xml");
    assert!(styles.contains(r##"formatCode="#,##0.00""##), "{styles}");
    let parsed = native_parse_bytes("book.xlsx", &bytes).unwrap().unwrap();
    assert_eq!(parsed["sheets"], 3);
    let text = parsed["content"].as_str().unwrap();
    for expected in ["단가 1,000원", "quote.xlsx#Sheet1!C4", "Scenario!B2"] {
        assert!(text.contains(expected), "{text}");
    }
    for bad in ["1e5", "12.", ".5", "1,000", "NaN", "0.12345678901"] {
        let sheet = Sheet::new("x", vec![vec![Cell::Fixed { fixed: bad.into() }]]);
        assert!(render_workbook(&[sheet]).is_err(), "{bad}");
    }
    assert!(render_workbook(&[]).is_err());
    let decoded: Vec<Cell> = serde_json::from_str(r#"[{"fixed": "1.50"}, 2, "t", null]"#).unwrap();
    assert_eq!(
        decoded[0],
        Cell::Fixed {
            fixed: "1.50".into()
        }
    );
}
