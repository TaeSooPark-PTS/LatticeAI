use std::io::{Cursor, Read, Write};

use serde_json::json;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::*;

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const LINKS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

const ROWS: &str = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>품목</t></is></c><c r="B1" s="1" t="inlineStr"><is><t>금액</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>사과</t></is></c><c r="B2" s="1"><v>1200</v></c></row><row r="5"><c r="A5" t="inlineStr"><is><t>배</t></is></c><c r="D5"><f>B2*2</f><v>2400</v></c></row>"#;

fn book(sheet: &str, styles: &str, calculation: &str) -> Vec<u8> {
    let link = |id: u32, kind: &str, target: &str| {
        format!(r#"<Relationship Id="rId{id}" Type="{LINKS}/{kind}" Target="{target}"/>"#)
    };
    let links = |inside: String| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inside}</Relationships>"#
        )
    };
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#
                .to_owned(),
        ),
        (
            "_rels/.rels",
            links(link(1, "officeDocument", "xl/workbook.xml")),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{MAIN}" xmlns:r="{LINKS}"><sheets><sheet name="숨김" sheetId="1" state="hidden" r:id="rId2"/><sheet name="매출" sheetId="2" r:id="rId1"/></sheets>{calculation}</workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            links(
                link(1, "worksheet", "worksheets/sheet1.xml")
                    + &link(2, "worksheet", "worksheets/sheet2.xml")
                    + &link(3, "styles", "styles.xml"),
            ),
        ),
        ("xl/worksheets/sheet1.xml", sheet.to_owned()),
        (
            "xl/worksheets/sheet2.xml",
            format!(r#"<worksheet xmlns="{MAIN}"><sheetData/></worksheet>"#),
        ),
        ("xl/styles.xml", styles.to_owned()),
        ("xl/media/untouched.bin", "그대로".to_owned()),
    ];
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn plain() -> Vec<u8> {
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData>{ROWS}</sheetData><mergeCells count="1"><mergeCell ref="F1:G2"/></mergeCells><pageMargins left="1" right="1" top="1" bottom="1" header="0" footer="0"/></worksheet>"#
    );
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}"><cellXfs count="1"><xf/></cellXfs><dxfs count="0" /><tableStyles count="0"/></styleSheet>"#
    );
    book(&sheet, &styles, r#"<calcPr calcId="191029"/>"#)
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut text = String::new();
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut entry = archive.by_name(name).unwrap();
    entry.read_to_string(&mut text).unwrap();
    text
}

fn change(kind: SheetChangeKind, target: &str, value: &str) -> SheetChange {
    SheetChange {
        kind,
        target: target.into(),
        value: value.into(),
        condition: None,
    }
}

fn made(bytes: &[u8], changes: &[SheetChange]) -> ChangedWorkbook {
    change_workbook("매출.xlsx", bytes, changes).unwrap()
}

fn shown_at(bytes: &[u8], at: (u32, u32)) -> Option<String> {
    let book = read_workbook("a.xlsx", bytes).unwrap().unwrap();
    shown(book.sheets[1].cells.get(&at))
}

#[test]
fn formulas_go_into_old_new_and_missing_rows() {
    let before = plain();
    let changes = [
        change(SheetChangeKind::Formula, "B6", "=SUM(B2:B5)"),
        change(SheetChangeKind::Formula, "B2", "=IF(1<2,3,4)"),
        change(SheetChangeKind::Formula, "B5", "=B2"),
        change(SheetChangeKind::Formula, "b3", "=B2+1"),
    ];
    let after = made(&before, &changes);
    for (at, text) in [
        ((5, 1), "=SUM(B2:B5)"),
        ((1, 1), "=IF(1<2,3,4)"),
        ((4, 1), "=B2"),
        ((2, 1), "=B2+1"),
        ((4, 3), "=B2*2"),
    ] {
        assert_eq!(shown_at(&after.bytes, at).as_deref(), Some(text));
    }
    let sheet = part(&after.bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains(r#"<c r="B2" s="1"><f>IF(1&lt;2,3,4)</f></c>"#));
    let places: Vec<usize> = [
        r#"r="2""#,
        r#"r="3""#,
        r#"r="A5""#,
        r#"r="B5""#,
        r#"r="D5""#,
    ]
    .iter()
    .map(|place| sheet.find(place).unwrap())
    .collect();
    assert!(places.is_sorted(), "{sheet}");
    assert_eq!(
        after.diff[2..5],
        ["@@ 매출!B2 @@", "-1200", "+=IF(1<2,3,4)"]
    );
    let book = part(&after.bytes, "xl/workbook.xml");
    assert!(book.contains(r#"<calcPr calcId="191029" fullCalcOnLoad="1"/>"#));
    assert_eq!(part(&after.bytes, "xl/media/untouched.bin"), "그대로");
}

#[test]
fn an_empty_column_gets_a_name_and_a_used_one_does_not() {
    let after = made(
        &plain(),
        &[change(SheetChangeKind::Column, "C", "비고 & 메모")],
    );
    assert_eq!(
        shown_at(&after.bytes, (0, 2)).as_deref(),
        Some("비고 & 메모")
    );
    let used = change_workbook(
        "a.xlsx",
        &plain(),
        &[change(SheetChangeKind::Column, "B", "x")],
    );
    assert!(matches!(used, Err(SheetEditError::ColumnInUse(column)) if column == "B"));
}

#[test]
fn rules_go_where_the_format_wants_them() {
    let changes = [
        change(SheetChangeKind::ConditionalFormat, "B2", "=B2>0"),
        SheetChange {
            condition: Some("=B2<0".into()),
            ..change(SheetChangeKind::ConditionalFormat, "B", "#ff0000")
        },
        change(SheetChangeKind::Validation, "B2:B9", "=B2<12000"),
        change(SheetChangeKind::Validation, "A2", "=A2>1"),
    ];
    let after = made(&plain(), &changes);
    let sheet = part(&after.bytes, "xl/worksheets/sheet1.xml");
    let places: Vec<usize> = [
        "</mergeCells>",
        r#"sqref="B2"><cfRule type="expression" dxfId="0" priority="1"><formula>B2&gt;0"#,
        r#"sqref="B1:B1048576"><cfRule type="expression" dxfId="1" priority="2"><formula>B2&lt;0"#,
        r#"<dataValidations count="2">"#,
        r#"sqref="B2:B9"><formula1>B2&lt;12000"#,
        r#"sqref="A2"><formula1>A2&gt;1"#,
        "<pageMargins",
    ]
    .iter()
    .map(|text| {
        sheet
            .find(text)
            .unwrap_or_else(|| panic!("{text} in {sheet}"))
    })
    .collect();
    assert!(places.is_sorted(), "{sheet}");
    let styles = part(&after.bytes, "xl/styles.xml");
    assert!(styles.contains(r#"<dxfs count="2"><dxf>"#), "{styles}");
    assert!(styles.contains("FFFF0000") && styles.contains("</dxfs><tableStyles"));
}

#[test]
fn a_bare_sheet_with_a_name_space_prefix_can_be_changed() {
    let sheet = format!(r#"<x:worksheet xmlns:x="{MAIN}"><x:sheetData/></x:worksheet>"#);
    let styles = format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs/></styleSheet>"#);
    let changes = [
        change(SheetChangeKind::Column, "A", "합계"),
        change(SheetChangeKind::Formula, "A2", "=1+1"),
        change(SheetChangeKind::ConditionalFormat, "A2", "=A2>1"),
        change(SheetChangeKind::Validation, "A2", "=A2>1"),
    ];
    let after = made(&book(&sheet, &styles, ""), &changes);
    assert_eq!(shown_at(&after.bytes, (0, 0)).as_deref(), Some("합계"));
    assert_eq!(shown_at(&after.bytes, (1, 0)).as_deref(), Some("=1+1"));
    let sheet = part(&after.bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains(r#"<x:dataValidations count="1"><x:dataValidation "#));
    let book = part(&after.bytes, "xl/workbook.xml");
    assert!(book.contains(r#"</sheets><calcPr fullCalcOnLoad="1"/>"#));
}

#[test]
fn what_would_break_the_workbook_is_refused() {
    let refused = |bytes: &[u8], kind, target: &str, value: &str| {
        change_workbook("a.xlsx", bytes, &[change(kind, target, value)])
            .unwrap_err()
            .to_string()
    };
    let bytes = plain();
    for (kind, target, value, reason) in [
        (SheetChangeKind::Formula, "G2", "=1", "merged"),
        (SheetChangeKind::Formula, "B2:B3", "=1", "no place"),
        (SheetChangeKind::Formula, "ZZZ1", "=1", "no place"),
        (SheetChangeKind::Formula, "B2", "=SUM(", "no formula"),
        (SheetChangeKind::Column, "B2", "x", "no place"),
    ] {
        let told = refused(&bytes, kind, target, value);
        assert!(told.contains(reason), "{told}");
    }
    let shared = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><f t="shared" ref="A1:A2" si="0">1+1</f></c></row></sheetData></worksheet>"#
    );
    let shared = book(&shared, "<styleSheet/>", "");
    assert!(refused(&shared, SheetChangeKind::Formula, "A1", "=2").contains("shared formula"));
    let odd = SheetChange {
        condition: Some("=B2>1".into()),
        ..change(SheetChangeKind::ConditionalFormat, "B2", "반짝")
    };
    let odd = change_workbook("a.xlsx", &bytes, &[odd]);
    assert!(matches!(odd, Err(SheetEditError::Colour(_))));
    let one = [change(SheetChangeKind::Formula, "B2", "=1")];
    assert!(matches!(
        change_workbook("a.csv", &bytes, &one),
        Err(SheetEditError::Format)
    ));
    assert!(matches!(
        change_workbook("a.xlsx", &bytes, &[]),
        Err(SheetEditError::Count)
    ));
}

#[test]
fn the_words_of_a_pack_are_understood() {
    let patch = json!([
        {"target": "B2", "value": "=B2>0", "change": "ConditionalFormat", "revision": 1},
        {"target": "A", "value": "식비", "kind": "column", "revision": 3},
    ]);
    let changes: Vec<SheetChange> = serde_json::from_value(patch).unwrap();
    assert_eq!(changes[0].kind, SheetChangeKind::ConditionalFormat);
    assert_eq!(changes[1].kind, SheetChangeKind::Column);
}
