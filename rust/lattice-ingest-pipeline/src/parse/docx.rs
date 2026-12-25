use super::{
    ooxml::{visit, Package, Xml},
    tables::{self, TableSink},
    ParseError, TextOutput,
};

pub(super) fn read(
    bytes: &[u8],
    output: &mut TextOutput,
    tables: Option<&mut TableSink>,
) -> Result<usize, ParseError> {
    let mut package = Package::open(bytes)?;
    let parts = package.relationships("")?;
    let document = parts
        .values()
        .find(|rel| rel.relation_type.ends_with("/officeDocument"))
        .ok_or(ParseError::Xml)?;
    let xml = package.part(&document.path)?;
    let mut paragraphs = 0;
    let mut paragraph = output.sub_buffer();
    let mut has_text = false;
    let mut body = false;
    let mut seen_body = false;
    let mut active_paragraph = false;
    let mut text_depth = None;
    let mut revision = None;
    visit(&xml, "document", |event, depth| {
        match event {
            Xml::Start(tag) => match tag.local_name().as_ref() {
                "body" if depth == 2 => {
                    if seen_body {
                        return Err(ParseError::Xml);
                    }
                    seen_body = true;
                    body = true;
                }
                "p" if depth == 3 && body => active_paragraph = true,
                "del" | "moveFrom" if active_paragraph && revision.is_none() => {
                    revision = Some(depth)
                }
                "t" if active_paragraph && revision.is_none() => text_depth = Some(depth),
                "tab" if active_paragraph && revision.is_none() => paragraph.push("\t"),
                "br" | "cr" if active_paragraph && revision.is_none() => paragraph.push("\n"),
                _ => {}
            },
            Xml::Text(text) if text_depth == Some(depth) => {
                paragraph.push(text);
                has_text |= !text.trim().is_empty();
            }
            Xml::End("p") if depth == 3 && active_paragraph => {
                if has_text {
                    if paragraphs != 0 {
                        output.push("\n\n");
                    }
                    output.join(&paragraph);
                    paragraphs += 1;
                }
                paragraph.content.clear();
                paragraph.chars = 0;
                has_text = false;
                active_paragraph = false;
            }
            Xml::End("body") if depth == 2 => body = false,
            Xml::End(_) if text_depth == Some(depth) => text_depth = None,
            Xml::End(_) if revision == Some(depth) => revision = None,
            _ => {}
        }
        Ok(())
    })?;
    if !seen_body {
        return Err(ParseError::Xml);
    }
    if let Some(sink) = tables {
        tables::docx::collect(&xml, sink);
    }
    Ok(paragraphs)
}
