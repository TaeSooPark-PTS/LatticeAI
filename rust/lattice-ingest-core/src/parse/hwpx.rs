use std::collections::HashSet;
use std::io::Cursor;

use lattice_core::archive_limits::{
    self, ArchiveBudget, MAX_DOC_ENTRY_BYTES, MAX_DOC_EXPANDED_BYTES, MAX_ENTRIES,
};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;
use zip::ZipArchive;

use super::{ParseError, TextOutput};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HwpxTable {
    pub section: u32,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct HwpxOutcome {
    pub sections: usize,
    pub paragraphs: usize,
    pub tables: Vec<HwpxTable>,
}

pub(super) fn read(bytes: &[u8], output: &mut TextOutput) -> Result<HwpxOutcome, ParseError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut scan_budget =
        ArchiveBudget::with_limits(MAX_ENTRIES, MAX_DOC_ENTRY_BYTES, MAX_DOC_EXPANDED_BYTES);
    let mut names = HashSet::new();
    let mut section_entries: Vec<(u32, String)> = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        scan_budget
            .add_entry(entry.size())
            .map_err(|_| ParseError::Limit)?;
        let name = entry.name()?;
        if entry.enclosed_name().is_none()
            || name.contains('\\')
            || name.split('/').any(|part| matches!(part, "." | ".."))
            || !names.insert(name.to_string())
            || entry.is_symlink()
        {
            return Err(ParseError::Part(name.into()));
        }
        if let Some(order) = section_order(&name) {
            section_entries.push((order, name.to_string()));
        }
    }
    section_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if section_entries.is_empty() {
        return Err(ParseError::Part("Contents/section0.xml".into()));
    }

    let mut read_budget =
        ArchiveBudget::with_limits(MAX_ENTRIES, MAX_DOC_ENTRY_BYTES, MAX_DOC_EXPANDED_BYTES);
    let mut outcome = HwpxOutcome {
        sections: section_entries.len(),
        ..HwpxOutcome::default()
    };

    for (section_idx, (_, entry_name)) in section_entries.iter().enumerate() {
        let entry = archive.by_name(entry_name)?;
        let size = entry.size();
        read_budget.add_entry(size).map_err(|_| ParseError::Limit)?;
        let xml = archive_limits::read_bounded(entry, size).map_err(|error| {
            if error.to_string() == archive_limits::limit_error().to_string() {
                ParseError::Limit
            } else {
                ParseError::Part(entry_name.clone())
            }
        })?;
        if xml.len() as u64 != size {
            return Err(ParseError::Part(entry_name.clone()));
        }
        parse_section_xml(&xml, (section_idx + 1) as u32, output, &mut outcome)?;
    }

    Ok(outcome)
}

fn section_order(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("contents/section")?;
    let digits = rest.strip_suffix(".xml")?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn parse_section_xml(
    xml: &[u8],
    section_number: u32,
    output: &mut TextOutput,
    outcome: &mut HwpxOutcome,
) -> Result<(), ParseError> {
    let mut reader = Reader::from_reader(xml);
    let mut depth = 0usize;
    let mut in_text = false;
    let mut table_depth = 0usize;
    let mut current_paragraph = String::new();
    let mut current_table: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_cell = String::new();
    let mut in_cell = false;

    loop {
        let event = reader.read_event().map_err(|_| ParseError::Xml)?;
        match event {
            Event::Start(tag) => {
                if depth >= 128 {
                    return Err(ParseError::Limit);
                }
                depth += 1;
                let local = tag.local_name().as_ref().to_string();
                match local.as_str() {
                    "t" => in_text = true,
                    "tbl" => {
                        table_depth += 1;
                        if table_depth == 1 {
                            current_table.clear();
                        }
                    }
                    "tr" if table_depth == 1 => current_row.clear(),
                    "tc" if table_depth == 1 => {
                        in_cell = true;
                        current_cell.clear();
                    }
                    "lineBreak" => {
                        push_fragment(in_cell, &mut current_cell, &mut current_paragraph, "\n")
                    }
                    "tab" => {
                        push_fragment(in_cell, &mut current_cell, &mut current_paragraph, "\t")
                    }
                    _ => {}
                }
            }
            Event::Empty(tag) => {
                let local = tag.local_name().as_ref().to_string();
                match local.as_str() {
                    "lineBreak" => {
                        push_fragment(in_cell, &mut current_cell, &mut current_paragraph, "\n")
                    }
                    "tab" => {
                        push_fragment(in_cell, &mut current_cell, &mut current_paragraph, "\t")
                    }
                    _ => {}
                }
            }
            Event::Text(text) if in_text => {
                let decoded = text.xml10_content();
                push_fragment(in_cell, &mut current_cell, &mut current_paragraph, &decoded);
            }
            Event::CData(text) if in_text => {
                let decoded = text.xml10_content();
                push_fragment(in_cell, &mut current_cell, &mut current_paragraph, &decoded);
            }
            Event::GeneralRef(reference) if in_text => {
                if let Some(ch) = reference.resolve_char_ref().map_err(|_| ParseError::Xml)? {
                    let mut buf = [0u8; 4];
                    let s = ch.encode_utf8(&mut buf);
                    push_fragment(in_cell, &mut current_cell, &mut current_paragraph, s);
                } else if let Some(resolved) =
                    quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                {
                    push_fragment(in_cell, &mut current_cell, &mut current_paragraph, resolved);
                }
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                let local = tag.local_name().as_ref().to_string();
                match local.as_str() {
                    "t" => in_text = false,
                    "p" => {
                        if in_cell {
                            if !current_cell.is_empty() && !current_cell.ends_with('\n') {
                                current_cell.push(' ');
                            }
                        } else {
                            let trimmed = current_paragraph.trim();
                            if !trimmed.is_empty() {
                                if outcome.paragraphs != 0 {
                                    output.push("\n\n");
                                }
                                output.push(trimmed);
                                outcome.paragraphs += 1;
                            }
                            current_paragraph.clear();
                        }
                    }
                    "tc" if table_depth == 1 => {
                        current_row.push(current_cell.trim().to_string());
                        current_cell.clear();
                        in_cell = false;
                    }
                    "tr" if table_depth == 1 => {
                        if current_row.iter().any(|cell| !cell.is_empty()) {
                            let line = current_row.join(" | ");
                            if outcome.paragraphs != 0 {
                                output.push("\n\n");
                            }
                            output.push(&line);
                            outcome.paragraphs += 1;
                            current_table.push(std::mem::take(&mut current_row));
                        } else {
                            current_row.clear();
                        }
                    }
                    "tbl" => {
                        if table_depth == 1 && current_table.len() >= 2 {
                            outcome.tables.push(HwpxTable {
                                section: section_number,
                                rows: std::mem::take(&mut current_table),
                            });
                        }
                        table_depth = table_depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    let trailing = current_paragraph.trim();
    if !trailing.is_empty() {
        if outcome.paragraphs != 0 {
            output.push("\n\n");
        }
        output.push(trailing);
        outcome.paragraphs += 1;
    }

    Ok(())
}

fn push_fragment(in_cell: bool, cell: &mut String, paragraph: &mut String, text: &str) {
    if in_cell {
        cell.push_str(text);
    } else {
        paragraph.push_str(text);
    }
}
