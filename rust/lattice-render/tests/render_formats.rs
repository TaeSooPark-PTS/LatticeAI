use lattice_ingest::parse::{native_parse_bytes, pdf};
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
