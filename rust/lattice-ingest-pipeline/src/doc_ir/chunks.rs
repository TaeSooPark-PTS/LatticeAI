use lattice_knowledge::graph_write::types::ChunkPiece;
use serde_json::json;

use super::Table;
use crate::document_structure::MAX_ROWS_PER_TABLE_CHUNK;
use crate::document_structure_parsers::build_semantic_table_chunks;

const MAX_LABEL_CHARS: usize = 200;

/// Search chunks for parsed tables.
///
/// Every row repeats the text of the merged cells that cover it and names its columns by the
/// full header path, so a chunk can be read without the rest of the table.
pub fn table_chunks<'a>(tables: impl IntoIterator<Item = &'a Table>) -> Vec<ChunkPiece> {
    let mut output = Vec::new();
    for (index, table) in tables.into_iter().enumerate() {
        let source = table.source();
        let label = table
            .caption()
            .or(source.sheet.as_deref())
            .map_or_else(|| format!("Table {}", index + 1), str::to_string);
        let (numbers, rows): (Vec<u32>, Vec<Vec<String>>) = table
            .filled_rows()
            .iter()
            .copied()
            .filter(|row| *row >= table.header_rows())
            .map(|row| {
                let texts: Vec<String> = table
                    .row(row)
                    .into_iter()
                    .map(|text| text.replace('\n', " "))
                    .collect();
                (row, texts)
            })
            .filter(|(_, texts)| texts.iter().any(|text| !text.is_empty()))
            .unzip();
        let labels: Vec<String> = table
            .column_labels()
            .into_iter()
            .map(|label| label.chars().take(MAX_LABEL_CHARS).collect())
            .collect();
        let mut chunks =
            build_semantic_table_chunks(&label, &labels, &rows, table.caption(), source.page);
        for (chunk, covered) in chunks
            .iter_mut()
            .zip(numbers.chunks(MAX_ROWS_PER_TABLE_CHUNK))
        {
            let last = table.cols() - 1;
            let ranges: Vec<String> = covered
                .iter()
                .map(|row| {
                    format!(
                        "{}:{}",
                        table.reference(*row, 0),
                        table.reference(*row, last)
                    )
                })
                .collect();
            chunk
                .fields
                .insert("cell_range".into(), json!(ranges.join(", ")));
            chunk.fields.insert("table_index".into(), json!(index + 1));
            chunk
                .fields
                .insert("header_rows".into(), json!(table.header_rows()));
            if let Some(section) = source.section {
                chunk.fields.insert("section_number".into(), json!(section));
            }
        }
        output.extend(chunks);
    }
    output
}
