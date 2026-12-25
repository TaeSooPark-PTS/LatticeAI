use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

use super::super::archive::Archive;
use super::super::hwpx_document::EditError;
use super::*;

const AT: &str = "2026-12-25T00:00:00Z";
const TYPES: &str =
    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#;
const STYLES: &str = r#"<w:styles xmlns:w="w"><w:style w:styleId="Body"/></w:styles>"#;
const LOOK: &str = r#"<w:rPr><w:rFonts w:ascii="Batang"/><w:sz w:val="22"/></w:rPr>"#;

fn relations(entries: &[(&str, &str)]) -> String {
    let entries: String = entries
        .iter()
        .enumerate()
        .map(|(index, (kind, target))| {
            format!(
                r#"<Relationship Id="r{index}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/>"#
            )
        })
        .collect();
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{entries}</Relationships>"#
    )
}

fn package(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

fn word(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="w" xmlns:m="m" xmlns:mc="mc"><w:body>{body}<w:sectPr><w:pgSz w:w="1"/></w:sectPr></w:body></w:document>"#
    )
}

fn simple(body: &str) -> Vec<u8> {
    package(&[
        ("[Content_Types].xml", TYPES),
        (
            "_rels/.rels",
            &relations(&[("officeDocument", "word/document.xml")]),
        ),
        ("word/document.xml", &word(body)),
    ])
}

fn p(inside: &str) -> String {
    format!(
        r#"<w:p w:rsidR="1"><w:pPr><w:pStyle w:val="Body"/><w:rPr><w:b/></w:rPr></w:pPr>{inside}</w:p>"#
    )
}

fn r(text: &str) -> String {
    format!("<w:r>{LOOK}<w:t>{text}</w:t></w:r>")
}

fn report() -> Vec<u8> {
    let body = p(&r("보고서 &amp; 요약"))
        + &p(&(r("매출은 100억")
            + r#"<w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> 원</w:t><w:footnoteReference w:id="2"/></w:r>"#
            + &r("이다.")))
        + &format!(
            "<w:tbl><w:tr><w:tc><w:tcPr/>{}</w:tc><w:tc>{}{}</w:tc></w:tr></w:tbl>",
            p(&r("구분")),
            p(&r("금액")),
            p(&r("(원)"))
        )
        + "<w:p/>"
        + &p(&(r(r#"쪽 "#)
            + r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>PAGE</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>7</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
            + &r("번")))
        + &p(&(r("가격을 ")
            + r#"<w:ins w:id="41" w:author="검토자" w:date="2026-12-01T00:00:00Z"><w:r><w:t>크게 </w:t></w:r></w:ins><w:del w:id="42" w:author="검토자"><w:r><w:delText>조금 </w:delText></w:r></w:del>"#
            + &r("올림")))
        + &p(&r("끝"));
    package(&[
        ("[Content_Types].xml", TYPES),
        (
            "_rels/.rels",
            &relations(&[("officeDocument", "word/document.xml")]),
        ),
        ("word/document.xml", &word(&body)),
        (
            "word/_rels/document.xml.rels",
            &relations(&[
                ("styles", "styles.xml"),
                ("footnotes", "footnotes.xml"),
                ("header", "header1.xml"),
            ]),
        ),
        ("word/styles.xml", STYLES),
        (
            "word/footnotes.xml",
            &format!(
                r#"<w:footnotes xmlns:w="w"><w:footnote w:id="2">{}</w:footnote></w:footnotes>"#,
                p(&(String::from("<w:r><w:footnoteRef/></w:r>") + &r("잠정치")))
            ),
        ),
        (
            "word/header1.xml",
            &format!(r#"<w:hdr xmlns:w="w">{}</w:hdr>"#, p(&r("대외비"))),
        ),
        ("word/media/image1.png", "picture"),
    ])
}

fn entry(bytes: &[u8], name: &str) -> String {
    let bytes = Archive::open(bytes)
        .expect("package")
        .part(name)
        .expect("entry");
    String::from_utf8(bytes).expect("text")
}

fn texts(document: &DocxDocument) -> Vec<(&str, &str)> {
    document
        .blocks()
        .iter()
        .map(|block| (block.id.as_str(), block.text.as_str()))
        .collect()
}

fn text<'a>(document: &'a DocxDocument, id: &str) -> &'a str {
    let block = document.blocks().iter().find(|block| block.id == id);
    block.expect("block").text.as_str()
}

fn replace(document: &DocxDocument, id: &str, new: &str) -> DocxPatch {
    DocxPatch::ReplaceText {
        block: id.into(),
        expected: text(document, id).into(),
        text: new.into(),
    }
}

fn insert(document: &DocxDocument, id: &str, new: &str) -> DocxPatch {
    DocxPatch::InsertAfter {
        block: id.into(),
        expected: text(document, id).into(),
        text: new.into(),
    }
}

fn delete(document: &DocxDocument, id: &str) -> DocxPatch {
    DocxPatch::DeleteParagraph {
        block: id.into(),
        expected: text(document, id).into(),
    }
}

fn edited(document: &DocxDocument, patches: &[DocxPatch]) -> Vec<u8> {
    let proposal = document.propose(patches, AT).expect("proposal");
    document.apply(&proposal).expect("applied")
}

#[test]
fn every_paragraph_is_read_with_its_place() {
    let document = DocxDocument::open(&report()).expect("document");
    assert_eq!(
        texts(&document),
        [
            ("document:0", "보고서 & 요약"),
            ("document:1", "매출은 100억 원\u{FFFC}이다."),
            ("document:2", "구분"),
            ("document:3", "금액"),
            ("document:4", "(원)"),
            ("document:5", ""),
            ("document:6", "쪽 \u{FFFC}\u{FFFC}\u{FFFC}7\u{FFFC}번"),
            ("document:7", "가격을 크게 올림"),
            ("document:8", "끝"),
            ("footnotes:0", "\u{FFFC}잠정치"),
            ("header1:0", "대외비"),
        ]
    );
}

#[test]
fn a_replacement_is_a_tracked_change_and_leaves_all_else_alone() {
    let bytes = report();
    let document = DocxDocument::open(&bytes).expect("document");
    let after = edited(
        &document,
        &[replace(
            &document,
            "document:1",
            "매출은 120억 원\u{FFFC}이다.",
        )],
    );
    let old = entry(&bytes, "word/document.xml");
    let new = entry(&after, "word/document.xml");
    let run = |content: &str| format!("<w:r>{LOOK}{content}</w:r>");
    let expected = format!(
        "{}<w:del w:id=\"43\" w:author=\"{AUTHOR}\" w:date=\"{AT}\">{}</w:del><w:ins w:id=\"44\" w:author=\"{AUTHOR}\" w:date=\"{AT}\">{}</w:ins>{}",
        run("<w:t xml:space=\"preserve\">매출은 1</w:t>"),
        run("<w:delText xml:space=\"preserve\">0</w:delText>"),
        run("<w:t xml:space=\"preserve\">2</w:t>"),
        run("<w:t xml:space=\"preserve\">0억</w:t>"),
    );
    assert_eq!(new, old.replace(&r("매출은 100억"), &expected));
    for name in [
        "word/styles.xml",
        "word/footnotes.xml",
        "word/header1.xml",
        "word/media/image1.png",
    ] {
        assert_eq!(entry(&bytes, name), entry(&after, name), "{name}");
    }
}

#[test]
fn notes_headers_cells_and_empty_paragraphs_take_text() {
    let document = DocxDocument::open(&report()).expect("document");
    let after = edited(
        &document,
        &[
            replace(&document, "footnotes:0", "\u{FFFC}확정치"),
            replace(&document, "header1:0", "사내용"),
            replace(&document, "document:3", "금액\t<합계>"),
            replace(&document, "document:5", "빈 문단"),
            replace(&document, "document:8", ""),
        ],
    );
    let after = DocxDocument::open(&after).expect("document");
    for (id, expected) in [
        ("footnotes:0", "\u{FFFC}확정치"),
        ("header1:0", "사내용"),
        ("document:3", "금액\t<합계>"),
        ("document:5", "빈 문단"),
        ("document:8", ""),
    ] {
        assert_eq!(text(&after, id), expected);
    }
    assert!(after.originals.iter().eq(document.originals.iter()));
}

#[test]
fn paragraphs_are_added_and_removed_as_tracked_changes() {
    let document = DocxDocument::open(&report()).expect("document");
    let bytes = edited(
        &document,
        &[
            insert(&document, "document:0", "첫째"),
            insert(&document, "document:0", "둘째"),
            insert(&document, "document:4", "칸 끝"),
            insert(&document, "document:8", "맺음"),
            delete(&document, "document:3"),
        ],
    );
    let after = DocxDocument::open(&bytes).expect("document");
    let body: Vec<&str> = after
        .blocks()
        .iter()
        .filter(|block| block.id.starts_with("document"))
        .map(|block| block.text.as_str())
        .collect();
    assert_eq!(body[..3], ["보고서 & 요약", "첫째", "둘째"]);
    assert_eq!(body[4..7], ["구분", "(원)", "칸 끝"]);
    assert_eq!(body.last(), Some(&"맺음"));
    assert_eq!(after.originals, document.originals);
    let xml = entry(&bytes, "word/document.xml");
    assert!(xml.contains("<w:p><w:pPr><w:pStyle w:val=\"Body\"/><w:rPr><w:ins "));

    let again = edited(
        &after,
        &[
            replace(&after, "document:1", "첫 번째"),
            delete(&after, "document:2"),
        ],
    );
    let shown = DocxDocument::open(&again).expect("document");
    assert_eq!(text(&shown, "document:1"), "첫 번째");
    let again = entry(&again, "word/document.xml");
    assert!(!again.contains("둘째"));
    assert_eq!(
        again.matches("<w:del ").count(),
        xml.matches("<w:del ").count(),
        "taking back an own insertion leaves no trace"
    );
}

#[test]
fn unsafe_edits_are_refused() {
    let document = DocxDocument::open(&report()).expect("document");
    let refused = |patches: &[DocxPatch]| {
        document
            .propose(patches, AT)
            .expect_err("the edit must be refused")
    };
    assert!(matches!(
        refused(&[replace(&document, "document:1", "매출은 없다.")]),
        EditError::CrossesObject(_)
    ));
    assert!(matches!(
        refused(&[replace(
            &document,
            "document:6",
            "쪽 \u{FFFC}\u{FFFC}\u{FFFC}8\u{FFFC}번"
        )]),
        EditError::CrossesObject(_)
    ));
    assert!(matches!(
        refused(&[replace(&document, "document:7", "가격을 많이 올림")]),
        EditError::Tracked(_)
    ));
    assert!(matches!(
        refused(&[replace(&document, "document:0", "\u{1}")]),
        EditError::InvalidText('\u{1}')
    ));
    assert!(matches!(
        refused(&[delete(&document, "document:2")]),
        EditError::NotRemovable(_)
    ));
    assert!(matches!(
        refused(&[delete(&document, "document:1")]),
        EditError::NotRemovable(_)
    ));
    assert!(matches!(
        refused(&[
            delete(&document, "document:0"),
            replace(&document, "document:0", "x")
        ]),
        EditError::Conflict(_)
    ));
    assert!(matches!(
        refused(&[DocxPatch::DeleteParagraph {
            block: "document:0".into(),
            expected: "다른 글".into()
        }]),
        EditError::Stale(_)
    ));
    assert!(document
        .propose(&[replace(&document, "document:8", "x")], "\"><x/>")
        .is_err());
}

#[test]
fn a_proposal_is_bound_to_its_document_and_changes() {
    let document = DocxDocument::open(&report()).expect("document");
    let proposal = document
        .propose(&[replace(&document, "document:8", "마침")], AT)
        .expect("proposal");
    assert_eq!(proposal.changes[0].before.as_deref(), Some("끝"));
    assert_eq!(proposal.changes[0].after.as_deref(), Some("마침"));
    assert_eq!(proposal.parts[0].name, "word/document.xml");
    let mut forged = proposal.clone();
    forged.patches = vec![replace(&document, "document:8", "몰래")];
    assert!(matches!(
        document.apply(&forged),
        Err(EditError::OtherResult)
    ));
    assert_ne!(
        forged.sha256().expect("hash"),
        proposal.sha256().expect("hash")
    );
    let other = document.apply(&proposal).expect("applied");
    assert!(matches!(
        DocxDocument::open(&other)
            .expect("document")
            .apply(&proposal),
        Err(EditError::OtherDocument)
    ));
}

#[test]
fn signed_and_damaged_documents_are_refused() {
    let signed = package(&[
        ("[Content_Types].xml", TYPES),
        (
            "_rels/.rels",
            &relations(&[("officeDocument", "word/document.xml")]),
        ),
        ("word/document.xml", &word("")),
        ("_xmlsignatures/sig1.xml", "<Signature/>"),
    ]);
    assert!(matches!(
        DocxDocument::open(&signed),
        Err(ParseError::Unsupported(_))
    ));
    let broken = simple("<w:p><w:r></w:p>");
    assert!(DocxDocument::open(&broken).is_err());
    assert!(DocxDocument::open(b"no package").is_err());
}

#[test]
fn random_edits_never_touch_anything_else() {
    const PIECES: &[&str] = &[
        "<w:r><w:t>가나</w:t></w:r>",
        "<w:r><w:rPr><w:b/></w:rPr><w:t>a&amp;b</w:t><w:br/><w:t>c</w:t></w:r>",
        "<w:r><w:tab/></w:r>",
        "<w:r/>",
        "<w:r><w:t/></w:r>",
        "<w:r><w:drawing><x/></w:drawing></w:r>",
        "<w:hyperlink><w:r><w:t>링크</w:t></w:r></w:hyperlink>",
        "<w:bookmarkStart w:id=\"3\"/>",
        "<m:oMath><m:r><m:t>x</m:t></m:r></m:oMath>",
        "<w:ins w:id=\"5\" w:author=\"Lattice AI\"><w:r><w:t>내 글</w:t></w:r></w:ins>",
        "<w:ins w:id=\"6\" w:author=\"남\"><w:r><w:t>남의 글</w:t></w:r></w:ins>",
        "<w:del w:id=\"7\" w:author=\"남\"><w:r><w:delText>지움</w:delText></w:r></w:del>",
        "<w:r><w:t>&#65;<![CDATA[c<d]]></w:t><w:lastRenderedPageBreak/><w:t>z</w:t></w:r>",
    ];
    const LETTERS: &[char] = &['가', 'a', '&', '<', '\n', '\t', '>', ' ', '새'];
    let mut state = 9u64;
    let mut random = |limit: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % limit
    };
    let mut done = 0;
    for round in 0..4_000 {
        let mut body = String::new();
        for _ in 0..3 {
            let inside: String = (0..random(5))
                .map(|_| PIECES[random(PIECES.len())])
                .collect();
            body.push_str(&p(&inside));
        }
        let document = DocxDocument::open(&simple(&body)).expect("document");
        let old = text(&document, "document:1").to_string();
        let mut chars: Vec<char> = old.chars().collect();
        let from = random(chars.len() + 1);
        let to = from + random(chars.len() - from + 1);
        let new: Vec<char> = (0..random(4))
            .map(|_| LETTERS[random(LETTERS.len())])
            .collect();
        chars.splice(from..to, new);
        let new: String = chars.into_iter().collect();
        let (patch, expected) = match round % 4 {
            0 => (
                insert(&document, "document:1", &new),
                vec![old.clone(), new],
            ),
            1 => (delete(&document, "document:1"), Vec::new()),
            _ => (replace(&document, "document:1", &new), vec![new]),
        };
        match document.propose(std::slice::from_ref(&patch), AT) {
            Ok(proposal) => {
                done += 1;
                let bytes = document.apply(&proposal).expect("applied");
                let result = DocxDocument::open(&bytes).expect("document");
                let shown: Vec<&str> = result
                    .blocks()
                    .iter()
                    .map(|block| block.text.as_str())
                    .collect();
                assert_eq!(shown[1..shown.len() - 1], expected, "{body}");
                assert_eq!(shown[0], text(&document, "document:0"));
                assert_eq!(shown.last(), Some(&text(&document, "document:2")));
                assert_eq!(result.originals, document.originals, "{body}");
            }
            Err(EditError::OtherResult) => panic!("{old:?} {patch:?}\n{body}"),
            Err(_) => {}
        }
    }
    assert!(done > 2_000, "{done}");
}

#[test]
fn large_documents_are_edited_quickly() {
    let body = p(&r("문단")).repeat(20_000);
    let started = std::time::Instant::now();
    let document = DocxDocument::open(&simple(&body)).expect("document");
    let patches: Vec<DocxPatch> = (0..5_000)
        .map(|index| replace(&document, &format!("document:{}", index * 3), "새 문단"))
        .collect();
    let result = DocxDocument::open(&edited(&document, &patches)).expect("document");
    assert_eq!(text(&result, "document:3"), "새 문단");
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}
