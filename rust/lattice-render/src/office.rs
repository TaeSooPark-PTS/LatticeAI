use std::io::{Cursor, Write};

use quick_xml::escape::escape;
use zip::write::SimpleFileOptions;

use crate::{DocSection, Result};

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
        xml.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="{REL}/{kind}" Target="{target}"/>"#
        ));
    }
    xml.push_str("</Relationships>");
    xml
}

pub(crate) fn package(main: &str, parts: Vec<(String, String, Option<&str>)>) -> Result<Vec<u8>> {
    package_files(main, parts, Vec::new())
}

/// A package that also holds whole workbooks.
pub(crate) fn package_files(
    main: &str,
    parts: Vec<(String, String, Option<&str>)>,
    workbooks: Vec<(String, Vec<u8>)>,
) -> Result<Vec<u8>> {
    let mut types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>"#.to_owned();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    if !workbooks.is_empty() {
        types.push_str(&format!(
            r#"<Default Extension="xlsx" ContentType="{}"/>"#,
            crate::RenderFormat::Xlsx.mime_type()
        ));
    }
    for (name, bytes) in workbooks {
        zip.start_file(name, options)?;
        zip.write_all(&bytes)?;
    }
    let mut part = |name: &str, xml: &str| -> Result<()> {
        zip.start_file(name, options)?;
        zip.write_all(XML.as_bytes())?;
        zip.write_all(xml.as_bytes())?;
        Ok(())
    };
    for (name, xml, content_type) in parts {
        if let Some(content_type) = content_type {
            types.push_str(&format!(r#"<Override PartName="/{name}" ContentType="application/vnd.openxmlformats-officedocument.{content_type}+xml"/>"#));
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
        out.push_str(&format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#));
    }
    out.push_str(&format!(
        r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
        xml_text(text)
    ));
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
