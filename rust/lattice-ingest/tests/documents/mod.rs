//! Office files built in memory for the ingestion tests.

use std::io::{Cursor, Write};

fn cell(properties: &str, text: &str) -> String {
    format!("<w:tc><w:tcPr>{properties}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
}

/// A DOCX with a two-row header over merged columns and a region merged over two rows.
pub fn merged_sales_docx(last_amount: &str) -> Vec<u8> {
    let header = "<w:trPr><w:tblHeader/></w:trPr>";
    let rows = [
        format!(
            "{header}{}{}",
            cell("<w:vMerge w:val=\"restart\"/>", "지역"),
            cell("<w:gridSpan w:val=\"2\"/>", "매출")
        ),
        format!(
            "{header}{}{}{}",
            cell("<w:vMerge/>", ""),
            cell("", "분기"),
            cell("", "금액")
        ),
        format!(
            "{}{}{}",
            cell("<w:vMerge w:val=\"restart\"/>", "서울"),
            cell("", "1분기"),
            cell("", "120")
        ),
        format!(
            "{}{}{}",
            cell("<w:vMerge/>", ""),
            cell("", "2분기"),
            cell("", last_amount)
        ),
    ];
    let body: String = rows
        .iter()
        .map(|row| format!("<w:tr>{row}</w:tr>"))
        .collect();
    let relationships = "<Relationships><Relationship Id=\"r1\" \
         Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" \
         Target=\"word/document.xml\"/></Relationships>";
    let document = format!(
        "<w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>분기 실적</w:t></w:r></w:p>\
         <w:tbl>{body}</w:tbl></w:body></w:document>"
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, part) in [
        ("[Content_Types].xml", "<Types/>"),
        ("_rels/.rels", relationships),
        ("word/document.xml", document.as_str()),
    ] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(part.as_bytes()).expect("part");
    }
    writer.finish().expect("package").into_inner()
}

/// The table chunks stored for the documents that are still current.
pub fn stored_table_chunks(db: &std::path::Path) -> Vec<String> {
    let conn = lattice_base::store::open_read_only(db).expect("open");
    let mut statement = conn
        .prepare(
            "SELECT text FROM chunks \
             WHERE json_extract(metadata_json, '$.strategy') = 'table_structured' ORDER BY id",
        )
        .expect("prepare");
    let rows = statement
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<Vec<String>, _>>()
        .expect("chunks");
    rows
}
