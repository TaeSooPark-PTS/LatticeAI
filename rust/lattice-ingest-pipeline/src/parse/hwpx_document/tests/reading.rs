use super::*;
use crate::parse::parse_document_bytes;
use crate::DocIR;

fn texts(document: &HwpxDocument) -> Vec<(&str, &str)> {
    document
        .blocks()
        .iter()
        .map(|block| (block.id.as_str(), block.text.as_str()))
        .collect()
}

#[test]
fn every_paragraph_is_read_with_its_place() {
    let bytes = report();
    let document = HwpxDocument::open(&bytes).expect("document");
    assert_eq!(document.bytes(), bytes);
    assert_eq!(
        texts(&document),
        [
            ("section0:0", "보고서 & 요약"),
            ("section0:1", "머리말"),
            ("section0:2", "매출은 100억 원\u{FFFC}이다.굵은\n글자"),
            ("section0:3", "\u{FFFC}잠정치"),
            ("section0:4", "\u{FFFC}"),
            ("section0:5", "표 1"),
            ("section0:6", "구분"),
            ("section0:7", "(단위: 원)"),
            ("section0:8", "금액"),
            ("section0:9", ""),
            ("section0:10", "\u{FFFC}"),
            ("section0:11", "안쪽"),
            ("section0:12", ""),
            ("section0:13", "가격을 올려 정함 삭제"),
            ("section0:14", "이어짐 끝"),
            ("section0:15", "\u{FFFC}\u{FFFC}책갈피"),
            ("section0:16", "글상자"),
            ("section1:0", "둘째 구역"),
            ("masterpage0:0", "바탕쪽"),
        ]
    );
    let place = |id: &str| document.block(id).expect("block").place.clone();
    assert_eq!(place("section0:4"), BlockPlace::Body);
    assert_eq!(place("section0:5"), BlockPlace::Caption { table: Some(0) });
    assert_eq!(
        place("section0:7"),
        BlockPlace::Cell {
            table: 0,
            row: 0,
            col: 0
        }
    );
    assert_eq!(
        place("section0:11"),
        BlockPlace::Cell {
            table: 1,
            row: 0,
            col: 0
        }
    );
    assert_eq!(
        place("section0:12"),
        BlockPlace::Cell {
            table: 0,
            row: 2,
            col: 0
        }
    );
    assert_eq!(place("section0:16"), BlockPlace::TextBox);
    let parent = |id: &str| document.block(id).expect("block").parent.clone();
    assert_eq!(parent("section0:11").as_deref(), Some("section0:10"));
    assert_eq!(parent("section0:13"), None);
}

#[test]
fn merged_tables_notes_and_headers_are_complete() {
    let document = HwpxDocument::open(&report()).expect("document");
    let table = &document.tables()[0];
    let cells: Vec<_> = table
        .cells
        .iter()
        .map(|cell| {
            let text = document.text_of(&cell.blocks);
            (cell.row, cell.col, cell.row_span, cell.col_span, text)
        })
        .collect();
    assert_eq!(
        cells,
        [
            (0, 0, 2, 1, "구분\n(단위: 원)".to_string()),
            (0, 1, 1, 1, "금액".into()),
            (1, 1, 1, 1, String::new()),
            (2, 0, 1, 2, "\u{FFFC}\n".into()),
        ]
    );
    assert_eq!(table.caption, ["section0:5"]);
    assert_eq!(document.tables()[1].block.as_deref(), Some("section0:10"));
    let stories: Vec<_> = document
        .stories()
        .iter()
        .map(|story| {
            let offset = story.anchor.as_ref().map(|anchor| anchor.offset);
            (
                story.kind,
                story.number,
                offset,
                document.text_of(&story.blocks),
            )
        })
        .collect();
    assert_eq!(
        stories,
        [
            (StoryKind::Header, None, Some(0), "머리말".to_string()),
            (
                StoryKind::Footnote,
                Some(1),
                Some("매출은 100억 원".len()),
                "\u{FFFC}잠정치".into()
            ),
            (StoryKind::MasterPage, None, None, "바탕쪽".into()),
        ]
    );
    assert_eq!(document.stories()[0].pages.as_deref(), Some("BOTH"));
}

#[test]
fn both_sides_of_tracked_changes_can_be_read() {
    let document = HwpxDocument::open(&report()).expect("document");
    let [insert, delete] = document.changes() else {
        panic!("two changes expected");
    };
    assert_eq!(insert.author.as_deref(), Some("검토자"));
    assert_eq!(insert.date.as_deref(), Some("2026-12-01T09:00:00Z"));
    assert_eq!((insert.kind, insert.closed), (TrackedKind::Insert, true));
    assert_eq!(delete.ranges.len(), 2);
    let version = |id, version| document.text_version(id, version).expect("block");
    assert_eq!(
        version("section0:13", TextVersion::Accepted),
        "가격을 올려 정함"
    );
    assert_eq!(
        version("section0:13", TextVersion::Original),
        "가격 정함 삭제"
    );
    assert_eq!(version("section0:14", TextVersion::Accepted), " 끝");
    assert_eq!(version("section0:14", TextVersion::Original), "이어짐 끝");
    assert_eq!(document.revisions()[0].author.as_deref(), Some("작성자"));
}

#[test]
fn the_tables_agree_with_the_document_parser() {
    let bytes = report();
    let document = HwpxDocument::open(&bytes).expect("document");
    let parsed = parse_document_bytes("a.hwpx", &bytes)
        .expect("readable")
        .expect("supported");
    let tables: Vec<_> = parsed.blocks.iter().filter_map(DocIR::as_table).collect();
    assert_eq!(tables.len(), document.tables().len());
    for (table, grid) in tables.iter().zip(document.tables()) {
        let cells: Vec<_> = grid
            .cells
            .iter()
            .map(|cell| (cell.row, cell.col, cell.row_span, cell.col_span))
            .collect();
        let known: Vec<_> = table
            .cells()
            .iter()
            .map(|cell| (cell.row, cell.col, cell.row_span, cell.col_span))
            .collect();
        assert_eq!(cells, known);
    }
}

#[test]
fn repository_samples_and_cells_without_addresses_are_read() {
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontend/public/quotes");
    for name in ["quote-A.hwpx", "quote-B.hwpx"] {
        let bytes = std::fs::read(folder.join(name)).expect("sample");
        let document = HwpxDocument::open(&bytes).expect("document");
        assert_eq!(document.tables().len(), 1);
        assert!(document.blocks().len() > 4);
    }
    let cell = |span: u32, text: &str| {
        format!("<hp:tc><hp:p><hp:run><hp:t>{text}</hp:t></hp:run></hp:p><hp:cellSpan rowSpan=\"{span}\" colSpan=\"1\"/></hp:tc>")
    };
    let table = format!(
        "<hp:tbl><hp:tr>{}{}</hp:tr><hp:tr>{}</hp:tr></hp:tbl>",
        cell(2, "a"),
        cell(1, "b"),
        cell(1, "c")
    );
    let document = HwpxDocument::open(&package(&[section(&table)], &[])).expect("document");
    let last = &document.tables()[0].cells[2];
    assert_eq!((last.row, last.col), (1, 1));
}

#[test]
fn encrypted_and_damaged_files_are_refused() {
    let one = [section(&p(&run(&t("a"))))];
    let manifest: &[u8] = b"<m><encryption-data/></m>";
    let encrypted = package(&one, &[("META-INF/manifest.xml", manifest)]);
    assert!(matches!(
        HwpxDocument::open(&encrypted),
        Err(ParseError::Unsupported(_))
    ));
    for xml in [
        "",
        "<a/>",
        "<hs:sec><hp:p>",
        "<hs:sec/><hs:sec/>",
        "<hs:sec>&x;</hs:sec>",
    ] {
        assert!(
            HwpxDocument::open(&package(&[xml.into()], &[])).is_err(),
            "{xml}"
        );
    }
    let deep = section(&"<a>".repeat(200));
    assert!(HwpxDocument::open(&package(&[deep], &[])).is_err());
    assert!(HwpxDocument::open(&package(&[], &[])).is_err());
    assert!(HwpxDocument::open(b"PK").is_err());
}
