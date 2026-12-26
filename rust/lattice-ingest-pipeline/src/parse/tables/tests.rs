use std::io::{Cursor, Write};

use lopdf::{dictionary, Document, Object, Stream};
use zip::write::SimpleFileOptions;

use super::super::{native_parse_bytes_full, parse_document, parse_document_bytes, ParsedDocument};
use super::{TableIssueReason, TableSink};
use crate::doc_ir::{Cell, HeaderBasis, ParentCell, Table, TableError, TableNote};

const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn package(parts: &[(&str, String)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

fn relationships(items: &[(&str, &str, &str)]) -> String {
    let items: Vec<String> = items
        .iter()
        .map(|(id, kind, target)| {
            format!(r#"<Relationship Id="{id}" Type="{RELS}/{kind}" Target="{target}"/>"#)
        })
        .collect();
    format!("<Relationships>{}</Relationships>", items.concat())
}

fn docx(body: &str) -> Vec<u8> {
    package(&[
        ("[Content_Types].xml", "<Types/>".into()),
        (
            "_rels/.rels",
            relationships(&[("r1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="w"><w:body>{body}</w:body></w:document>"#),
        ),
    ])
}

fn xlsx(sheet: &str) -> Vec<u8> {
    package(&[
        ("[Content_Types].xml", "<Types/>".into()),
        (
            "_rels/.rels",
            relationships(&[("r1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="r"><sheets><sheet name="실적" sheetId="1" r:id="r1"/></sheets></workbook>"#
                .into(),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            relationships(&[("r1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!("<worksheet>{sheet}</worksheet>"),
        ),
    ])
}

fn hwpx(section: &str) -> Vec<u8> {
    package(&[(
        "Contents/section0.xml",
        format!(r#"<hs:sec xmlns:hs="s" xmlns:hp="p">{section}</hs:sec>"#),
    )])
}

fn pdf(content: &str, rotate: i64) -> Vec<u8> {
    let mut document = Document::with_version("1.5");
    let pages = document.new_object_id();
    let font = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let resources = document.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
    });
    let stream = Stream::new(dictionary! {}, content.as_bytes().to_vec());
    let stream = document.add_object(stream);
    let page = document.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => stream, "Rotate" => rotate,
    });
    document.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
            "Resources" => resources,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        }),
    );
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("pdf");
    bytes
}

fn parse(name: &str, bytes: &[u8]) -> ParsedDocument {
    parse_document_bytes(name, bytes)
        .expect("parse")
        .expect("supported")
}

fn tables(document: &ParsedDocument) -> Vec<&Table> {
    document
        .blocks
        .iter()
        .filter_map(|block| block.as_table())
        .collect()
}

fn layout(table: &Table) -> Vec<(u32, u32, u32, u32, &str)> {
    table
        .cells()
        .iter()
        .map(|cell| {
            (
                cell.row,
                cell.col,
                cell.row_span,
                cell.col_span,
                cell.text.as_str(),
            )
        })
        .collect()
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(limit)) as u32
    }
}

/// Covers a grid with random rectangles, so the correct layout is known.
fn random_cells(random: &mut Random) -> (u32, u32, Vec<Cell>) {
    let (rows, cols) = (2 + random.below(7), 2 + random.below(6));
    let mut taken = vec![vec![false; cols as usize]; rows as usize];
    let mut cells = Vec::new();
    for row in 0..rows {
        for col in 0..cols {
            if taken[row as usize][col as usize] {
                continue;
            }
            let free = (col..cols)
                .take_while(|next| !taken[row as usize][*next as usize])
                .count() as u32;
            let merge = random.below(3) == 0;
            let width = if merge { 1 + random.below(free) } else { 1 };
            let height = if merge {
                1 + random.below(rows - row)
            } else {
                1
            };
            for line in &mut taken[row as usize..(row + height) as usize] {
                line[col as usize..(col + width) as usize].fill(true);
            }
            cells.push(Cell::new(row, col, format!("c{}", cells.len())).spanning(height, width));
        }
    }
    (rows, cols, cells)
}

fn covering(cells: &[Cell], row: u32, col: u32) -> &Cell {
    cells
        .iter()
        .find(|cell| {
            (cell.row..cell.row + cell.row_span).contains(&row)
                && (cell.col..cell.col + cell.col_span).contains(&col)
        })
        .expect("covered")
}

fn docx_table(rows: u32, cols: u32, cells: &[Cell]) -> String {
    let mut xml = String::from("<w:tbl>");
    for row in 0..rows {
        xml.push_str("<w:tr>");
        let mut col = 0;
        while col < cols {
            let cell = covering(cells, row, col);
            let merge = match (cell.row_span > 1, cell.row == row) {
                (true, true) => r#"<w:vMerge w:val="restart"/>"#,
                (true, false) => "<w:vMerge/>",
                _ => "",
            };
            let text = if cell.row == row {
                cell.text.as_str()
            } else {
                ""
            };
            xml.push_str(&format!(
                r#"<w:tc><w:tcPr><w:gridSpan w:val="{}"/>{merge}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#,
                cell.col_span
            ));
            col += cell.col_span;
        }
        xml.push_str("</w:tr>");
    }
    xml + "</w:tbl>"
}

fn hwpx_table(rows: u32, cells: &[Cell], addressed: bool) -> String {
    let mut xml = String::from("<hp:tbl>");
    for row in 0..rows {
        xml.push_str("<hp:tr>");
        for cell in cells.iter().filter(|cell| cell.row == row) {
            let address = if addressed {
                format!(r#"<hp:cellAddr colAddr="{}" rowAddr="{row}"/>"#, cell.col)
            } else {
                String::new()
            };
            xml.push_str(&format!(
                r#"<hp:tc><hp:subList><hp:p><hp:run><hp:t>{}</hp:t></hp:run></hp:p></hp:subList>{address}<hp:cellSpan colSpan="{}" rowSpan="{}"/></hp:tc>"#,
                cell.text, cell.col_span, cell.row_span
            ));
        }
        xml.push_str("</hp:tr>");
    }
    xml + "</hp:tbl>"
}

fn html_table(rows: u32, cells: &[Cell]) -> String {
    let mut page = String::from("<html><body><p>앞글</p><table>");
    for row in 0..rows {
        page.push_str("<tr>");
        for cell in cells.iter().filter(|cell| cell.row == row) {
            page.push_str(&format!(
                r#"<td rowspan="{}" colspan="{}">{}"#,
                cell.row_span, cell.col_span, cell.text
            ));
        }
    }
    page + "</table></body></html>"
}

fn pptx(shapes: &str) -> Vec<u8> {
    package(&[
        ("[Content_Types].xml", "<Types/>".into()),
        (
            "_rels/.rels",
            relationships(&[("r1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="p" xmlns:r="{RELS}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            relationships(&[("r1", "slide", "slides/slide1.xml")]),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ])
}

fn pptx_table(rows: u32, cols: u32, cells: &[Cell]) -> String {
    let mut xml = String::from("<p:graphicFrame><a:graphic><a:graphicData><a:tbl>");
    for row in 0..rows {
        xml.push_str("<a:tr>");
        for col in 0..cols {
            let cell = covering(cells, row, col);
            let mut marks = String::new();
            if (cell.row, cell.col) == (row, col) {
                marks = format!(
                    r#" gridSpan="{}" rowSpan="{}""#,
                    cell.col_span, cell.row_span
                );
            }
            if col > cell.col {
                marks.push_str(r#" hMerge="1""#);
            }
            if row > cell.row {
                marks.push_str(r#" vMerge="1""#);
            }
            let text = if (cell.row, cell.col) == (row, col) {
                cell.text.as_str()
            } else {
                ""
            };
            xml.push_str(&format!(
                "<a:tc{marks}><a:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></a:txBody></a:tc>"
            ));
        }
        xml.push_str("</a:tr>");
    }
    xml + "</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
}

fn reference(row: u32, col: u32) -> String {
    format!("{}{}", char::from(b'A' + col as u8), row + 1)
}

fn xlsx_sheet(rows: u32, cells: &[Cell]) -> String {
    let mut xml = String::from("<sheetData>");
    for row in 0..rows {
        xml.push_str(&format!(r#"<row r="{}">"#, row + 1));
        for cell in cells.iter().filter(|cell| cell.row == row) {
            xml.push_str(&format!(
                r#"<c r="{}" t="inlineStr"><is><t>{}</t></is></c>"#,
                reference(row, cell.col),
                cell.text
            ));
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData><mergeCells>");
    for cell in cells.iter().filter(|cell| cell.is_merged()) {
        xml.push_str(&format!(
            r#"<mergeCell ref="{}:{}"/>"#,
            reference(cell.row, cell.col),
            reference(cell.row + cell.row_span - 1, cell.col + cell.col_span - 1)
        ));
    }
    xml + "</mergeCells>"
}

fn pdf_table(cells: &[Cell], left: f32, top: f32, boxes: bool) -> String {
    let (width, height) = (70.0, 24.0);
    let mut content = String::new();
    for cell in cells {
        let x0 = left + cell.col as f32 * width;
        let x1 = x0 + cell.col_span as f32 * width;
        let y1 = top - cell.row as f32 * height;
        let y0 = y1 - cell.row_span as f32 * height;
        content.push_str(&if boxes {
            format!("{x0} {y0} {} {} re S\n", x1 - x0, y1 - y0)
        } else {
            format!(
                "{x0} {y0} m {x1} {y0} l S {x0} {y1} m {x1} {y1} l S \
                 {x0} {y0} 0.5 {} re f {x1} {y0} 0.5 {} re f\n",
                y1 - y0,
                y1 - y0
            )
        });
        content.push_str(&format!(
            "BT /F1 9 Tf 1 0 0 1 {} {} Tm ({}) Tj ET\n",
            x0 + 4.0,
            (y0 + y1) / 2.0 - 3.0,
            cell.text
        ));
    }
    content
}

#[test]
fn random_merged_layouts_are_read_without_a_misplaced_cell() {
    let mut random = Random(20_261_224);
    for round in 0..400 {
        let (rows, cols, cells) = random_cells(&mut random);
        let expected = Table::new(crate::doc_ir::TableParts::new(
            crate::doc_ir::TableSource::new(crate::doc_ir::TableFormat::Docx),
            cells.clone(),
        ))
        .expect("valid layout");
        let documents = [
            ("a.docx", docx(&docx_table(rows, cols, &cells))),
            ("a.hwpx", hwpx(&hwpx_table(rows, &cells, true))),
            ("a.hwpx", hwpx(&hwpx_table(rows, &cells, false))),
            ("a.xlsx", xlsx(&xlsx_sheet(rows, &cells))),
            ("a.html", html_table(rows, &cells).into_bytes()),
            ("a.pptx", pptx(&pptx_table(rows, cols, &cells))),
        ];
        for (name, bytes) in documents {
            let parsed = parse(name, &bytes);
            assert!(parsed.table_issues.is_empty(), "{round} {name}");
            let found = tables(&parsed);
            assert_eq!(found.len(), 1, "{round} {name}");
            assert_eq!(layout(found[0]), layout(&expected), "{round} {name}");
        }
    }
}

/// A drawn grid shows only edges that some cell uses, so rows and columns no cell starts or ends
/// at cannot be seen. Cells are compared after dropping them.
fn drawn(cells: &[Cell]) -> Vec<(u32, u32, u32, u32, String)> {
    let edges = |pick: fn(&Cell) -> [u32; 2]| {
        let mut edges: Vec<u32> = cells.iter().flat_map(pick).collect();
        edges.sort_unstable();
        edges.dedup();
        edges
    };
    let rows = edges(|cell| [cell.row, cell.row + cell.row_span]);
    let cols = edges(|cell| [cell.col, cell.col + cell.col_span]);
    let at = |edges: &[u32], edge: u32| edges.partition_point(|known| *known < edge) as u32;
    cells
        .iter()
        .map(|cell| {
            let (row, col) = (at(&rows, cell.row), at(&cols, cell.col));
            (
                row,
                col,
                at(&rows, cell.row + cell.row_span) - row,
                at(&cols, cell.col + cell.col_span) - col,
                cell.text.clone(),
            )
        })
        .collect()
}

#[test]
fn random_drawn_layouts_are_read_without_a_misplaced_cell() {
    let mut random = Random(94_102);
    for round in 0..400 {
        let (_, _, cells) = random_cells(&mut random);
        if cells.len() < 2 {
            continue;
        }
        let content = pdf_table(&cells, 40.0, 700.0, round % 2 == 0);
        let parsed = parse("a.pdf", &pdf(&content, 0));
        assert!(parsed.table_issues.is_empty(), "{round}");
        let found = tables(&parsed);
        assert_eq!(found.len(), 1, "{round}");
        let seen: Vec<_> = layout(found[0])
            .into_iter()
            .map(|(row, col, height, width, text)| (row, col, height, width, text.to_string()))
            .collect();
        assert_eq!(seen, drawn(&cells), "{round}");
        assert!(found[0].cells().iter().all(|cell| cell.bbox.is_some()));
    }
}

#[test]
fn docx_keeps_nesting_headers_offsets_and_visible_text_only() {
    let cell = |inner: &str| format!("<w:tc>{inner}</w:tc>");
    let text = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
    let nested = format!(
        "<w:tbl><w:tr>{}{}</w:tr></w:tbl>",
        cell(&text("n1")),
        cell(&text("n2"))
    );
    let body = format!(
        "<w:p><w:r><w:t>본문</w:t></w:r></w:p><w:tbl>\
         <w:tr><w:trPr><w:tblHeader/></w:trPr>{}{}</w:tr>\
         <w:tr><w:trPr><w:gridBefore w:val=\"1\"/></w:trPr>{}</w:tr>\
         <w:tr>{}{}</w:tr></w:tbl>",
        cell(&text("A")),
        cell(&text("B")),
        cell(&format!("{}{nested}{}", text("앞"), text("뒤"))),
        cell(
            "<w:tcPr><w:tcPrChange><w:tcPr><w:gridSpan w:val=\"9\"/></w:tcPr></w:tcPrChange></w:tcPr>\
             <w:p><w:pPr><w:tabs><w:tab w:val=\"left\"/></w:tabs></w:pPr><w:ins><w:r><w:t>새</w:t></w:r></w:ins>\
             <w:del><w:r><w:delText>옛</w:delText></w:r></w:del><w:r><w:tab/><w:t>글 &amp; 값</w:t></w:r></w:p>"
        ),
        cell("<w:tcPr><w:vMerge/></w:tcPr><w:p/>"),
    );
    let parsed = parse("a.docx", &docx(&body));
    let found = tables(&parsed);
    assert_eq!(found.len(), 2);
    assert_eq!(
        layout(found[0]),
        [
            (0, 0, 1, 1, "A"),
            (0, 1, 1, 1, "B"),
            (1, 1, 1, 1, "앞\n뒤"),
            (2, 0, 1, 1, "새\t글 & 값"),
            (2, 1, 1, 1, ""),
        ]
    );
    assert_eq!(found[0].cell_at(1, 0), None);
    assert_eq!(found[0].header_basis(), HeaderBasis::Declared);
    assert_eq!(found[0].header_rows(), 1);
    assert_eq!(
        found[0].notes(),
        [TableNote::BrokenMerge { row: 2, col: 1 }]
    );
    let parent = ParentCell {
        table: 0,
        row: 1,
        col: 1,
    };
    assert_eq!(found[1].source().parent, Some(parent));
}

#[test]
fn hwpx_reads_captions_header_marks_and_nested_tables() {
    let cell = |text: &str, header: u8, row: u32, col: u32, extra: &str| {
        format!(
            r#"<hp:tc header="{header}"><hp:subList><hp:p><hp:run><hp:t>{text}<hp:lineBreak/>끝</hp:t>{extra}</hp:run></hp:p></hp:subList><hp:cellAddr colAddr="{col}" rowAddr="{row}"/><hp:cellSpan colSpan="1" rowSpan="1"/></hp:tc>"#
        )
    };
    let nested = format!(
        "<hp:tbl><hp:tr>{}</hp:tr></hp:tbl>",
        cell("속", 0, 0, 0, "")
    );
    let section = format!(
        "<hp:p><hp:run><hp:tbl><hp:caption><hp:subList><hp:p><hp:run><hp:t>표 1</hp:t></hp:run></hp:p></hp:subList></hp:caption>\
         <hp:tr>{}{}</hp:tr><hp:tr>{}{}</hp:tr></hp:tbl></hp:run></hp:p>",
        cell("가", 1, 0, 0, ""),
        cell("나", 1, 0, 1, ""),
        cell("다", 1, 1, 0, ""),
        cell("라", 0, 1, 1, &nested),
    );
    let parsed = parse("a.hwpx", &hwpx(&section));
    let found = tables(&parsed);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].caption(), Some("표 1"));
    assert_eq!(found[0].header_rows(), 1);
    assert_eq!(found[0].header_basis(), HeaderBasis::Declared);
    assert_eq!(found[0].row_path(1), ["다\n끝"]);
    assert_eq!(found[0].source().section, Some(1));
    assert_eq!(
        found[1].source().parent.map(|cell| (cell.row, cell.col)),
        Some((1, 1))
    );
    assert_eq!(found[1].cells()[0].text, "속\n끝");
}

#[test]
fn xlsx_reports_offsets_hidden_values_and_broken_merges() {
    let value =
        |at: &str, text: &str| format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#);
    let data = format!(
        r#"<sheetData><row r="3">{}{}</row><row r="4">{}</row></sheetData>"#,
        value("C3", "제목"),
        value("D3", "숨음"),
        value("D4", "7"),
    );
    let parsed = parse(
        "a.xlsx",
        &xlsx(&format!(
            r#"{data}<mergeCells><mergeCell ref="$C$3:$D$3"/></mergeCells>"#
        )),
    );
    let table = tables(&parsed)[0];
    assert_eq!(layout(table), [(0, 0, 1, 2, "제목"), (1, 1, 1, 1, "7")]);
    assert_eq!(table.source().sheet.as_deref(), Some("실적"));
    assert_eq!(table.reference(1, 1), "D4");
    assert_eq!(
        table.notes(),
        [TableNote::CoveredText {
            row: 0,
            col: 1,
            text: "숨음".into()
        }]
    );
    for (merge, reason) in [
        (
            r#"<mergeCell ref="C3:D3"/><mergeCell ref="D3:E4"/>"#,
            TableIssueReason::Invalid(TableError::Overlap { row: 0, col: 1 }),
        ),
        (r#"<mergeCell ref="oops"/>"#, TableIssueReason::Unreadable),
        (
            r#"<mergeCell ref="A1:XFD1048576"/>"#,
            TableIssueReason::Invalid(TableError::TooLarge),
        ),
    ] {
        let parsed = parse(
            "a.xlsx",
            &xlsx(&format!("{data}<mergeCells>{merge}</mergeCells>")),
        );
        assert!(parsed.blocks.is_empty(), "{merge}");
        assert_eq!(parsed.table_issues.len(), 1, "{merge}");
        assert_eq!(parsed.table_issues[0].reason, reason, "{merge}");
        assert!(parsed.fields["content"]
            .as_str()
            .is_some_and(|text| text.contains("제목")));
    }
}

#[test]
fn html_reads_captions_header_groups_and_open_ended_cells() {
    let page = r#"<table><caption>분기 <b>실적</b></caption>
        <thead><tr><th rowspan=2>구분</th><th colspan=2>매출</th></tr><tr><th>1분기</th><th>2분기</th></tr></thead>
        <tbody><tr><td rowspan=0>서울</td><td>10<br>백만</td><td>20 <script>x</script></td></tr><tr><td>30</td><td>40</td></tr></tbody>
        <tbody><tr><td>부산</td><td>5</td><td>6</td></tr></tbody></table>"#;
    let parsed = parse("a.html", page.as_bytes());
    let found = tables(&parsed);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].caption(), Some("분기 실적"));
    assert_eq!(found[0].header_rows(), 2);
    assert_eq!(found[0].column_labels()[2], "매출 / 2분기");
    assert_eq!(
        layout(found[0])[4..],
        [
            (2, 0, 2, 1, "서울"),
            (2, 1, 1, 1, "10\n백만"),
            (2, 2, 1, 1, "20"),
            (3, 1, 1, 1, "30"),
            (3, 2, 1, 1, "40"),
            (4, 0, 1, 1, "부산"),
            (4, 1, 1, 1, "5"),
            (4, 2, 1, 1, "6"),
        ]
    );
}

#[test]
fn html_tables_that_only_arrange_the_page_are_left_out() {
    let inner = "<table><tr><th>이름<th>값<tr><td>가<td>1</table>";
    let page = format!(
        r#"<table><tr><td>메뉴</td><td>{inner}</td></tr></table>
        <table role="presentation"><tr><td>a</td><td>b</td></tr></table>
        <table><tr><th>묶음</th></tr><tr><td>{inner}</td></tr></table>"#
    );
    let parsed = parse("a.html", page.as_bytes());
    let found = tables(&parsed);
    assert_eq!(found.len(), 3);
    assert_eq!(layout(found[0])[3], (1, 1, 1, 1, "1"));
    assert_eq!(found[0].source().parent, None);
    assert_eq!(
        found[2].source().parent,
        Some(ParentCell {
            table: 1,
            row: 1,
            col: 0
        })
    );
}

#[test]
fn html_spans_far_beyond_the_table_stay_small() {
    let page = "<table><tr><td colspan=99999999 rowspan=4000000000>a</td></tr></table>".repeat(3);
    let parsed = parse("a.html", page.as_bytes());
    assert_eq!(tables(&parsed).len() + parsed.table_issues.len(), 3);
}

#[test]
fn pptx_names_the_slide_and_reports_text_under_a_merge() {
    let table = r#"<p:graphicFrame><a:graphic><a:graphicData><a:tbl><a:tblPr firstRow="1"/>
        <a:tr><a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>제목</a:t></a:r></a:p></a:txBody></a:tc>
        <a:tc hMerge="1"><a:txBody><a:p><a:r><a:t>숨음</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
        <a:tr><a:tc><a:txBody><a:p><a:r><a:t>a</a:t></a:r></a:p><a:p><a:r><a:t>b</a:t></a:r></a:p></a:txBody></a:tc>
        <a:tc><a:txBody><a:p/></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#;
    let parsed = parse("a.pptx", &pptx(table));
    let found = tables(&parsed);
    assert_eq!(found[0].source().page, Some(1));
    assert_eq!(found[0].header_rows(), 1);
    assert_eq!(layout(found[0])[1], (1, 0, 1, 1, "a\nb"));
    assert_eq!(
        found[0].notes(),
        [TableNote::CoveredText {
            row: 0,
            col: 1,
            text: "숨음".into()
        }]
    );
}

#[test]
fn pdf_follows_transforms_rotation_open_sides_and_nesting() {
    let cells = [
        Cell::new(0, 0, "Head").spanning(1, 2),
        Cell::new(1, 0, "a"),
        Cell::new(1, 1, "b"),
    ];
    let expected = [(0, 0, 1, 2, "Head"), (1, 0, 1, 1, "a"), (1, 1, 1, 1, "b")];
    let plain = pdf_table(&cells, 40.0, 700.0, true);
    let scaled = format!("q 0.5 0 0 0.5 10 20 cm {plain} Q");
    for (content, rotate) in [(plain.as_str(), 0), (&scaled, 0)] {
        let parsed = parse("a.pdf", &pdf(content, rotate));
        assert_eq!(layout(tables(&parsed)[0]), expected);
    }
    let sideways = format!("q 0 1 -1 0 600 0 cm {plain} Q");
    let parsed = parse("a.pdf", &pdf(&sideways, 90));
    let table = tables(&parsed)[0];
    assert_eq!(layout(table), expected);
    let area = table.bbox().expect("bbox");
    assert!(
        (area.x0 - 40.0).abs() < 1.0 && (area.y1 - 700.0).abs() < 1.0,
        "{area:?}"
    );

    let open = "40 700 m 240 700 l S 40 676 m 240 676 l S 40 652 m 240 652 l S \
        140 700 m 140 652 l S BT /F1 9 Tf 44 684 Td (L1) Tj 100 0 Td (R1) Tj \
        -100 -24 Td (L2) Tj 100 0 Td (R2) Tj ET";
    let parsed = parse("a.pdf", &pdf(open, 0));
    assert_eq!(
        layout(tables(&parsed)[0]),
        [
            (0, 0, 1, 1, "L1"),
            (0, 1, 1, 1, "R1"),
            (1, 0, 1, 1, "L2"),
            (1, 1, 1, 1, "R2")
        ]
    );

    let inner = pdf_table(&cells, 60.0, 660.0, true);
    let nested = format!(
        "40 500 300 200 re S 340 500 200 200 re S {inner} BT /F1 9 Tf 350 600 Td (side) Tj ET"
    );
    let parsed = parse("a.pdf", &pdf(&nested, 0));
    let found = tables(&parsed);
    assert_eq!(found.len(), 2);
    assert_eq!(layout(found[0]), [(0, 0, 1, 1, ""), (0, 1, 1, 1, "side")]);
    assert_eq!(layout(found[1]), expected);
    assert_eq!(
        found[1].source().parent,
        Some(ParentCell {
            table: 0,
            row: 0,
            col: 0
        })
    );
}

#[test]
fn pdf_marks_what_it_cannot_be_sure_of() {
    let aligned = "BT /F1 9 Tf 40 700 Td (Item) Tj 200 0 Td (Price) Tj -200 -14 Td (Tea) Tj \
        200 0 Td (3) Tj ET";
    let parsed = parse("a.pdf", &pdf(aligned, 0));
    let table = tables(&parsed)[0];
    assert_eq!(table.row(1), ["Tea", "3"]);
    assert_eq!(table.notes(), [TableNote::SpansUnknown]);

    let small = [Cell::new(0, 0, "s1"), Cell::new(0, 1, "s2")];
    let large = [0, 1, 2, 3].map(|row| Cell::new(row, 0, format!("l{row}")));
    let mixed = format!(
        "{} {} {aligned}",
        pdf_table(&large, 40.0, 500.0, true),
        pdf_table(&small, 40.0, 600.0, true)
    );
    let parsed = parse("a.pdf", &pdf(&mixed, 0));
    let first: Vec<&str> = tables(&parsed)
        .iter()
        .map(|table| table.cells()[0].text.as_str())
        .collect();
    assert_eq!(first, ["Item", "s1", "l0"]);

    let grid = "40 676 100 24 re S 140 676 100 24 re S ";
    let jump = format!("{grid} BT /F1 9 Tf 44 684 Td [(L) -11000 (R)] TJ ET");
    let parsed = parse("a.pdf", &pdf(&jump, 0));
    assert_eq!(
        tables(&parsed)[0].notes(),
        [TableNote::UncertainText { row: 0, col: 0 }]
    );

    let stair = "40 600 m 240 600 l S 40 700 m 240 700 l S 40 600 m 40 700 l S \
        240 600 m 240 700 l S 140 600 m 140 650 l S 140 650 m 240 650 l S";
    let parsed = parse("a.pdf", &pdf(stair, 0));
    assert!(parsed.blocks.is_empty());
    assert_eq!(parsed.table_issues[0].reason, TableIssueReason::Shape);
}

#[test]
fn reading_tables_does_not_change_the_text() {
    let mut random = Random(7);
    let (rows, cols, cells) = random_cells(&mut random);
    for (name, bytes) in [
        ("a.docx", docx(&docx_table(rows, cols, &cells))),
        ("a.hwpx", hwpx(&hwpx_table(rows, &cells, true))),
        ("a.xlsx", xlsx(&xlsx_sheet(rows, &cells))),
        ("a.pdf", pdf(&pdf_table(&cells, 40.0, 700.0, true), 0)),
        ("a.html", html_table(rows, &cells).into_bytes()),
        ("a.pptx", pptx(&pptx_table(rows, cols, &cells))),
    ] {
        let before = native_parse_bytes_full(name, &bytes)
            .expect("parse")
            .expect("supported");
        assert_eq!(parse(name, &bytes).fields, before, "{name}");
    }
    assert!(parse_document_bytes("a.txt", b"x")
        .expect("parse")
        .is_none());
    assert!(TableSink::default().finish().0.is_empty());
}

#[tokio::test]
async fn documents_parse_on_a_blocking_thread() {
    let cells = [Cell::new(0, 0, "a"), Cell::new(0, 1, "b")];
    let bytes = docx(&docx_table(1, 2, &cells));
    let parsed = parse_document("a.docx", &bytes)
        .await
        .expect("parse")
        .expect("supported");
    assert_eq!(tables(&parsed).len(), 1);
    assert!(parse_document("a.txt", &bytes)
        .await
        .expect("parse")
        .is_none());
}
