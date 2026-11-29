use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write};

use quick_xml::escape::escape;
use zip::write::SimpleFileOptions;

use crate::{Cell, DocSection, RenderError, Result};

pub(crate) const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";

pub(crate) fn xml_text(text: &str) -> String {
    let valid: String = text
        .chars()
        .filter(|c| matches!(*c, '\t' | '\r' | '\n' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
        .collect();
    escape(valid).into_owned()
}

pub(crate) fn relationships(parts: &[(&str, &str)]) -> String {
    let mut xml = String::from(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for (index, (kind, target)) in parts.iter().enumerate() {
        let id = index + 1;
        write!(
            xml,
            r#"<Relationship Id="rId{id}" Type="{REL}/{kind}" Target="{target}"/>"#
        )
        .unwrap();
    }
    xml.push_str("</Relationships>");
    xml
}

pub(crate) fn package(main: &str, parts: Vec<(String, String, Option<&str>)>) -> Result<Vec<u8>> {
    let mut types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>"#.to_owned();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut part = |name: &str, xml: &str| -> Result<()> {
        zip.start_file(name, options)?;
        zip.write_all(XML.as_bytes())?;
        zip.write_all(xml.as_bytes())?;
        Ok(())
    };
    for (name, xml, content_type) in parts {
        if let Some(content_type) = content_type {
            write!(types, r#"<Override PartName="/{name}" ContentType="application/vnd.openxmlformats-officedocument.{content_type}+xml"/>"#).unwrap();
        }
        part(&name, &xml)?;
    }
    types.push_str("</Types>");
    part("[Content_Types].xml", &types)?;
    part("_rels/.rels", &relationships(&[("officeDocument", main)]))?;
    Ok(zip.finish()?.into_inner())
}

fn paragraph(out: &mut String, text: &str, style: Option<&str>) {
    out.push_str("<w:p>");
    if let Some(style) = style {
        write!(out, r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#).unwrap();
    }
    write!(
        out,
        r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
        xml_text(text)
    )
    .unwrap();
}

pub fn render_docx(title: &str, body: &str, sections: &[DocSection]) -> Result<Vec<u8>> {
    const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let mut document = format!(r#"<w:document xmlns:w="{NS}"><w:body>"#);
    if !title.is_empty() {
        paragraph(&mut document, title, Some("Title"));
    }
    for line in body.lines() {
        paragraph(&mut document, line, None);
    }
    for section in sections {
        paragraph(&mut document, &section.heading, Some("Heading1"));
        for line in section.body.lines() {
            paragraph(&mut document, line, None);
        }
    }
    document.push_str(
        r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#,
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:rPr><w:b/><w:sz w:val="48"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style></w:styles>"#
    );
    package(
        "word/document.xml",
        vec![
            (
                "word/document.xml".into(),
                document,
                Some("wordprocessingml.document.main"),
            ),
            (
                "word/styles.xml".into(),
                styles,
                Some("wordprocessingml.styles"),
            ),
            (
                "word/_rels/document.xml.rels".into(),
                relationships(&[("styles", "styles.xml")]),
                None,
            ),
        ],
    )
}

fn sheet_name(name: &str) -> String {
    let mut units = 0;
    let name: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take_while(|c| {
            units += c.len_utf16();
            units <= 31
        })
        .collect();
    let name = name.trim_matches(|c: char| c == '\'' || c.is_whitespace());
    if name.is_empty() || name.eq_ignore_ascii_case("history") {
        "Sheet1".into()
    } else {
        name.into()
    }
}

fn column_name(mut index: usize) -> String {
    let mut letters = Vec::new();
    loop {
        letters.push((b'A' + (index % 26) as u8) as char);
        if index < 26 {
            return letters.into_iter().rev().collect();
        }
        index = index / 26 - 1;
    }
}

pub fn render_xlsx(name: &str, rows: &[Vec<Cell>]) -> Result<Vec<u8>> {
    if rows.len() > 1_048_576 || rows.iter().any(|row| row.len() > 16_384) {
        return Err(RenderError::InvalidInput(
            "worksheet dimensions exceed Excel limits".into(),
        ));
    }
    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let mut sheet = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    let mut strings = String::new();
    let mut ids = HashMap::new();
    let mut count = 0;
    for (index, row) in rows.iter().enumerate() {
        let row_number = index + 1;
        write!(sheet, r#"<row r="{row_number}">"#).unwrap();
        for (column, cell) in row.iter().enumerate() {
            let address = format!("{}{row_number}", column_name(column));
            match cell {
                Cell::Empty => write!(sheet, r#"<c r="{address}"/>"#).unwrap(),
                Cell::Number(number) if number.is_finite() => {
                    write!(sheet, r#"<c r="{address}"><v>{number}</v></c>"#).unwrap();
                }
                Cell::Number(_) => {
                    return Err(RenderError::InvalidInput(
                        "worksheet numbers must be finite".into(),
                    ))
                }
                Cell::Text(value) => {
                    count += 1;
                    let next = ids.len();
                    let id = ids.entry(value).or_insert_with(|| {
                        write!(
                            strings,
                            r#"<si><t xml:space="preserve">{}</t></si>"#,
                            xml_text(value)
                        )
                        .unwrap();
                        next
                    });
                    write!(sheet, r#"<c r="{address}" t="s"><v>{id}</v></c>"#).unwrap();
                }
            }
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");
    let strings = format!(
        r#"<sst xmlns="{NS}" count="{count}" uniqueCount="{}">{strings}</sst>"#,
        ids.len()
    );
    let workbook = format!(
        r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        xml_text(&sheet_name(name))
    );
    package(
        "xl/workbook.xml",
        vec![
            (
                "xl/workbook.xml".into(),
                workbook,
                Some("spreadsheetml.sheet.main"),
            ),
            (
                "xl/worksheets/sheet1.xml".into(),
                sheet,
                Some("spreadsheetml.worksheet"),
            ),
            (
                "xl/sharedStrings.xml".into(),
                strings,
                Some("spreadsheetml.sharedStrings"),
            ),
            (
                "xl/_rels/workbook.xml.rels".into(),
                relationships(&[
                    ("worksheet", "worksheets/sheet1.xml"),
                    ("sharedStrings", "sharedStrings.xml"),
                ]),
                None,
            ),
        ],
    )
}
