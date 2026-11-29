use super::{
    ooxml::{relationship_id, visit, Package, Xml},
    ParseError, TextOutput,
};

pub(super) fn read(bytes: &[u8], output: &mut TextOutput) -> Result<usize, ParseError> {
    let mut package = Package::open(bytes)?;
    let parts = package.relationships("")?;
    let presentation = parts
        .values()
        .find(|rel| rel.relation_type.ends_with("/officeDocument"))
        .ok_or(ParseError::Xml)?;
    let xml = package.part(&presentation.path)?;
    let mut ids = Vec::new();
    visit(&xml, b"presentation", |event, depth| {
        if let Xml::Start(tag) = event {
            if depth == 3 && tag.local_name().as_ref() == b"sldId" {
                ids.push(relationship_id(tag)?);
            }
        }
        Ok(())
    })?;
    if ids.is_empty() {
        return Ok(0);
    }
    let relations = package.relationships(&presentation.path)?;
    for (index, id) in ids.iter().enumerate() {
        let part = relations
            .get(id)
            .filter(|part| part.relation_type.ends_with("/slide"))
            .ok_or(ParseError::Xml)?;
        let xml = package.part(&part.path)?;
        if index != 0 {
            output.push("\n\n");
        }
        output.push(&format!("[Slide {}]\n", index + 1));
        read_slide(&xml, output)?;
    }
    Ok(ids.len())
}

fn read_slide(xml: &[u8], output: &mut TextOutput) -> Result<(), ParseError> {
    let mut shape = false;
    let mut body = false;
    let mut shapes = 0;
    let mut paragraphs = 0;
    let mut text_depth = None;
    visit(xml, b"sld", |event, depth| {
        match event {
            Xml::Start(tag) => match tag.local_name().as_ref() {
                b"sp" if depth == 4 => {
                    shape = true;
                    paragraphs = 0;
                }
                b"txBody" if shape && depth == 5 => {
                    body = true;
                    if shapes != 0 {
                        output.push("\n");
                    }
                    shapes += 1;
                }
                b"p" if body && depth == 6 => {
                    if paragraphs != 0 {
                        output.push("\n");
                    }
                    paragraphs += 1;
                }
                b"br" if body && depth == 7 => output.push("\u{b}"),
                b"t" if body && depth == 8 => text_depth = Some(depth),
                _ => {}
            },
            Xml::Text(text) if text_depth == Some(depth) => output.push(text),
            Xml::End(b"sp") if depth == 4 => shape = false,
            Xml::End(b"txBody") if depth == 5 => body = false,
            Xml::End(_) if text_depth == Some(depth) => text_depth = None,
            _ => {}
        }
        Ok(())
    })
}
