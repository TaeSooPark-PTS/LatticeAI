use super::super::xlsx::coordinates;
use super::{Draft, TableIssueReason, TableSink};
use crate::doc_ir::{Cell, TableFormat, TableNote, TableSource, MAX_COVERED_SLOTS};

const MAX_ROW: usize = 1_048_576;
const MAX_COLUMN: usize = 16_384;

struct Area {
    row: u32,
    col: u32,
    rows: u32,
    cols: u32,
}

fn area(reference: &str) -> Option<Area> {
    let reference = reference.replace('$', "");
    let (first, last) = reference
        .split_once(':')
        .unwrap_or((reference.as_str(), reference.as_str()));
    let (first, last) = (coordinates(first).ok()?, coordinates(last).ok()?);
    let ordered = first.0 <= last.0 && first.1 <= last.1;
    if first.0 == 0 || first.1 == 0 || last.0 > MAX_ROW || last.1 > MAX_COLUMN || !ordered {
        return None;
    }
    Some(Area {
        row: first.0 as u32 - 1,
        col: first.1 as u32 - 1,
        rows: (last.0 - first.0) as u32 + 1,
        cols: (last.1 - first.1) as u32 + 1,
    })
}

/// Builds one table from the used range of a sheet.
///
/// `cells` are sorted and use sheet positions. Values stored under a merged range are kept as
/// notes, because the spreadsheet does not show them.
pub(in super::super) fn collect(
    sheet: &str,
    mut cells: Vec<Cell>,
    merges: &[Option<String>],
    sink: &mut TableSink,
) {
    let source = TableSource {
        sheet: Some(sheet.to_string()),
        ..TableSource::new(TableFormat::Xlsx)
    };
    let parsed: Option<Vec<Area>> = merges
        .iter()
        .map(|reference| area(reference.as_deref()?))
        .collect();
    let Some(areas) = parsed else {
        sink.issue(Some(source), TableIssueReason::Unreadable);
        return;
    };
    let covered: u64 = areas
        .iter()
        .map(|area| u64::from(area.rows) * u64::from(area.cols) - 1)
        .sum();
    if covered > MAX_COVERED_SLOTS as u64 {
        let reason = TableIssueReason::Invalid(crate::doc_ir::TableError::TooLarge);
        sink.issue(Some(source), reason);
        return;
    }
    let mut hidden = Vec::new();
    let mut anchors = Vec::new();
    for area in areas.iter().filter(|area| area.rows * area.cols > 1) {
        let mut anchored = false;
        for row in area.row..area.row + area.rows {
            let start = cells.partition_point(|cell| (cell.row, cell.col) < (row, area.col));
            let end =
                cells.partition_point(|cell| (cell.row, cell.col) < (row, area.col + area.cols));
            for (index, cell) in cells.iter_mut().enumerate().take(end).skip(start) {
                if (cell.row, cell.col) == (area.row, area.col) {
                    (cell.row_span, cell.col_span) = (area.rows, area.cols);
                    anchored = true;
                } else {
                    hidden.push(index);
                }
            }
        }
        if !anchored {
            anchors.push(Cell::new(area.row, area.col, "").spanning(area.rows, area.cols));
        }
    }
    hidden.sort_unstable();
    hidden.dedup();
    let mut notes = Vec::with_capacity(hidden.len());
    let mut skip = hidden.into_iter().peekable();
    let mut kept = Vec::with_capacity(cells.len() + anchors.len());
    for (index, cell) in cells.into_iter().enumerate() {
        if skip.next_if_eq(&index).is_some() && !cell.is_merged() {
            notes.push(cell);
        } else {
            kept.push(cell);
        }
    }
    kept.append(&mut anchors);
    let row = kept.iter().map(|cell| cell.row).min().unwrap_or(0);
    let col = kept.iter().map(|cell| cell.col).min().unwrap_or(0);
    for cell in &mut kept {
        cell.row -= row;
        cell.col -= col;
    }
    let mut draft = Draft::new(TableSource {
        origin: (row, col),
        ..source
    });
    draft.parts.cells = kept;
    draft.parts.notes = notes
        .into_iter()
        .map(|cell| TableNote::CoveredText {
            row: cell.row - row,
            col: cell.col - col,
            text: cell.text,
        })
        .collect();
    sink.add(vec![draft]);
}
