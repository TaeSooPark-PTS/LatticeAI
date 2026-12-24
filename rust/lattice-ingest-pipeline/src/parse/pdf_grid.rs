use std::collections::BTreeMap;

use super::tables::{Draft, TableIssueReason, TableSink};
use crate::doc_ir::{BBox, Cell, TableError, TableFormat, TableNote, TableSource};

/// Lines closer than this many points count as one.
const SNAP: f32 = 2.5;
/// Shortest side of a grid cell, in points.
const MIN_CELL: f32 = 3.0;
const MAX_LINES: usize = 4_000;
const MAX_GRID_CELLS: usize = 200_000;

/// A horizontal or vertical line. `at` is its fixed coordinate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    horizontal: bool,
    at: f32,
    from: f32,
    to: f32,
}

impl Line {
    pub fn between(start: (f32, f32), end: (f32, f32)) -> Option<Self> {
        let (width, height) = ((end.0 - start.0).abs(), (end.1 - start.1).abs());
        let horizontal = width >= height;
        let (length, drift) = if horizontal {
            (width, height)
        } else {
            (height, width)
        };
        let valid = length.is_finite() && length >= 1.0 && drift <= 1.0;
        valid.then(|| {
            let (at, from, to) = if horizontal {
                ((start.1 + end.1) / 2.0, start.0, end.0)
            } else {
                ((start.0 + end.0) / 2.0, start.1, end.1)
            };
            Self {
                horizontal,
                at,
                from: from.min(to),
                to: from.max(to),
            }
        })
    }

    fn crosses(&self, other: &Self) -> bool {
        let within = |line: &Self, at: f32| line.from - SNAP <= at && at <= line.to + SNAP;
        within(self, other.at) && within(other, self.at)
    }
}

/// Text placed by one positioning step.
#[derive(Debug, Clone)]
pub struct Fragment {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub text: String,
    pub uncertain: bool,
    /// Width on the page, when the font gives its metrics.
    pub known_width: Option<f32>,
}

impl Fragment {
    /// Where the text ends, when the font gives its metrics.
    pub fn end(&self) -> Option<f32> {
        self.known_width.map(|width| self.x + width)
    }

    /// Width from the font, or estimated from character classes when it omits its metrics.
    fn width(&self) -> f32 {
        if let Some(width) = self.known_width {
            return width;
        }
        let ems: f32 = self
            .text
            .chars()
            .map(|ch| match ch {
                'm' | 'w' | 'M' | 'W' => 0.94,
                'A'..='Z' => 0.72,
                ' ' => 0.28,
                _ if ch.is_ascii() => 0.56,
                _ => 1.0,
            })
            .sum();
        ems * self.size
    }
}

/// Joins pieces of the same line and drops duplicates such as double-drawn borders.
fn merged(mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by(|a, b| {
        a.horizontal
            .cmp(&b.horizontal)
            .then(a.at.total_cmp(&b.at))
            .then(a.from.total_cmp(&b.from))
    });
    let mut output: Vec<Line> = Vec::new();
    let mut start = 0;
    while start < lines.len() {
        let first = lines[start];
        let mut end = start + 1;
        while lines
            .get(end)
            .is_some_and(|line| line.horizontal == first.horizontal && line.at - first.at <= SNAP)
        {
            end += 1;
        }
        let group = &mut lines[start..end];
        group.sort_by(|a, b| a.from.total_cmp(&b.from));
        let mut current = Line {
            at: first.at,
            ..group[0]
        };
        for line in &group[1..] {
            if line.from <= current.to + SNAP {
                current.to = current.to.max(line.to);
            } else {
                output.push(current);
                current = Line {
                    at: first.at,
                    ..*line
                };
            }
        }
        output.push(current);
        start = end;
    }
    output
}

fn find(parents: &mut [usize], mut node: usize) -> usize {
    while parents[node] != node {
        parents[node] = parents[parents[node]];
        node = parents[node];
    }
    node
}

fn components(lines: &[Line]) -> Vec<Vec<Line>> {
    let mut parents: Vec<usize> = (0..lines.len()).collect();
    let split = lines.partition_point(|line| !line.horizontal);
    for vertical in 0..split {
        for horizontal in split..lines.len() {
            if lines[vertical].crosses(&lines[horizontal]) {
                let (a, b) = (find(&mut parents, vertical), find(&mut parents, horizontal));
                parents[a.max(b)] = a.min(b);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<Line>> = BTreeMap::new();
    for (index, line) in lines.iter().enumerate() {
        groups
            .entry(find(&mut parents, index))
            .or_default()
            .push(*line);
    }
    groups.into_values().collect()
}

/// Grid positions from the lines across an axis, plus the ends of the lines along it, because
/// many tables leave out their outer borders.
fn axis(across: &[Line], along: &[Line]) -> Vec<f32> {
    let mut positions: Vec<f32> = across.iter().map(|line| line.at).collect();
    let low = along.iter().map(|line| line.from).min_by(f32::total_cmp);
    let high = along.iter().map(|line| line.to).max_by(f32::total_cmp);
    positions.sort_by(f32::total_cmp);
    if let (Some(low), Some(high)) = (low, high) {
        if positions
            .first()
            .is_none_or(|first| low < first - 2.0 * SNAP)
        {
            positions.insert(0, low);
        }
        if positions.last().is_none_or(|last| high > last + 2.0 * SNAP) {
            positions.push(high);
        }
    }
    positions.dedup_by(|next, kept| *next - *kept < MIN_CELL);
    positions
}

struct Grid {
    /// Column edges from left to right.
    xs: Vec<f32>,
    /// Row edges from top to bottom.
    ys: Vec<f32>,
    cells: Vec<Cell>,
    /// Index of the cell that covers each grid position, row by row.
    slots: Vec<usize>,
}

impl Grid {
    fn bounds(&self) -> BBox {
        BBox {
            x0: self.xs[0],
            y0: self.ys[self.ys.len() - 1],
            x1: self.xs[self.xs.len() - 1],
            y1: self.ys[0],
        }
    }

    fn area(&self) -> f32 {
        let bounds = self.bounds();
        (bounds.x1 - bounds.x0) * (bounds.y1 - bounds.y0)
    }

    fn cell_containing(&self, x: f32, y: f32) -> Option<usize> {
        let col = self.xs.partition_point(|edge| *edge <= x).checked_sub(1)?;
        let row = self.ys.partition_point(|edge| *edge > y).checked_sub(1)?;
        let cols = self.xs.len() - 1;
        (col < cols)
            .then(|| self.slots.get(row * cols + col).copied())
            .flatten()
    }
}

fn has_border(lines: &[Line], at: f32, middle: f32) -> bool {
    let first = lines.partition_point(|line| line.at < at - MIN_CELL);
    lines[first..]
        .iter()
        .take_while(|line| line.at <= at + MIN_CELL)
        .any(|line| line.from <= middle && middle <= line.to)
}

/// Splits a group of connected lines into cells. Slots without a line between them are one cell.
fn grid(lines: &[Line]) -> Result<Option<Grid>, TableIssueReason> {
    let split = lines.partition_point(|line| !line.horizontal);
    let (vertical, horizontal) = lines.split_at(split);
    let xs = axis(vertical, horizontal);
    let mut ys = axis(horizontal, vertical);
    ys.reverse();
    let (cols, rows) = (xs.len().saturating_sub(1), ys.len().saturating_sub(1));
    if vertical.is_empty() || horizontal.is_empty() || rows * cols < 2 {
        return Ok(None);
    }
    if rows * cols > MAX_GRID_CELLS {
        return Err(TableIssueReason::Invalid(TableError::TooLarge));
    }
    let mut parents: Vec<usize> = (0..rows * cols).collect();
    for row in 0..rows {
        for col in 0..cols {
            let slot = row * cols + col;
            let (middle_x, middle_y) =
                ((xs[col] + xs[col + 1]) / 2.0, (ys[row] + ys[row + 1]) / 2.0);
            let right = (col + 1 < cols && !has_border(vertical, xs[col + 1], middle_y))
                .then_some(slot + 1);
            let below = (row + 1 < rows && !has_border(horizontal, ys[row + 1], middle_x))
                .then_some(slot + cols);
            for other in right.into_iter().chain(below) {
                let (a, b) = (find(&mut parents, slot), find(&mut parents, other));
                parents[a.max(b)] = a.min(b);
            }
        }
    }
    let mut regions: BTreeMap<usize, (usize, usize, usize, usize, usize)> = BTreeMap::new();
    for slot in 0..rows * cols {
        let (row, col) = (slot / cols, slot % cols);
        let region = regions
            .entry(find(&mut parents, slot))
            .or_insert((row, col, row, col, 0));
        region.0 = region.0.min(row);
        region.1 = region.1.min(col);
        region.2 = region.2.max(row);
        region.3 = region.3.max(col);
        region.4 += 1;
    }
    let mut cells = Vec::with_capacity(regions.len());
    let mut slots = vec![0; rows * cols];
    for (top, left, bottom, right, count) in regions.into_values() {
        let (height, width) = (bottom - top + 1, right - left + 1);
        if height * width != count {
            return Err(TableIssueReason::Shape);
        }
        for row in top..=bottom {
            slots[row * cols + left..=row * cols + right].fill(cells.len());
        }
        let mut cell = Cell::new(top as u32, left as u32, "").spanning(height as u32, width as u32);
        cell.bbox = Some(BBox {
            x0: xs[left],
            y0: ys[bottom + 1],
            x1: xs[right + 1],
            y1: ys[top],
        });
        cells.push(cell);
    }
    if cells.len() < 2 {
        return Ok(None);
    }
    Ok(Some(Grid {
        xs,
        ys,
        cells,
        slots,
    }))
}

/// Groups fragments into visual lines, top to bottom and left to right.
fn visual_lines(mut fragments: Vec<Fragment>) -> Vec<Vec<Fragment>> {
    fragments.sort_by(|a, b| b.y.total_cmp(&a.y));
    let mut lines: Vec<Vec<Fragment>> = Vec::new();
    for fragment in fragments {
        match lines.last_mut() {
            Some(line) if line[0].y - fragment.y <= (line[0].size * 0.35).max(1.0) => {
                line.push(fragment);
            }
            _ => lines.push(vec![fragment]),
        }
    }
    for line in &mut lines {
        line.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    lines
}

fn joined(line: &[Fragment]) -> String {
    let mut text = String::new();
    let mut end: Option<f32> = None;
    for fragment in line {
        if end.is_some_and(|end| fragment.x - end > fragment.size * 0.2)
            && !text.ends_with(char::is_whitespace)
            && !fragment.text.starts_with(char::is_whitespace)
        {
            text.push(' ');
        }
        text.push_str(&fragment.text);
        end = Some(fragment.x + fragment.width());
    }
    text.trim().to_string()
}

fn text_of(fragments: Vec<Fragment>) -> String {
    let lines: Vec<String> = visual_lines(fragments)
        .iter()
        .map(|line| joined(line))
        .filter(|line| !line.is_empty())
        .collect();
    lines.join("\n")
}

struct Column {
    x: f32,
    text: String,
}

fn columns(line: &[Fragment]) -> Vec<Column> {
    let mut output: Vec<Vec<Fragment>> = Vec::new();
    for fragment in line {
        let near = output
            .last()
            .and_then(|group| group.last())
            .is_some_and(|last| {
                fragment.x - (last.x + last.width()) < fragment.size.max(last.size)
            });
        match output.last_mut() {
            Some(group) if near => group.push(fragment.clone()),
            _ => output.push(vec![fragment.clone()]),
        }
    }
    output
        .iter()
        .map(|group| Column {
            x: group[0].x,
            text: joined(group),
        })
        .filter(|column| !column.text.is_empty())
        .collect()
}

/// Tables without drawn lines: consecutive lines whose texts start at the same positions.
///
/// Each table comes with the height of its first line.
fn aligned(source: &TableSource, fragments: Vec<Fragment>) -> Vec<(f32, Draft)> {
    let lines = visual_lines(fragments);
    let rows: Vec<Vec<Column>> = lines.iter().map(|line| columns(line)).collect();
    let mut drafts = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let header = &rows[start];
        let same = |row: &Vec<Column>| {
            row.len() == header.len()
                && row
                    .iter()
                    .zip(header)
                    .all(|(a, b)| (a.x - b.x).abs() <= 8.0)
        };
        let mut end = start + 1;
        while header.len() > 1 && rows.get(end).is_some_and(same) {
            end += 1;
        }
        if end - start > 1 {
            let mut draft = Draft::new(source.clone());
            for (row, columns) in rows[start..end].iter().enumerate() {
                for (col, column) in columns.iter().enumerate() {
                    draft
                        .parts
                        .cells
                        .push(Cell::new(row as u32, col as u32, column.text.clone()));
                }
            }
            draft.parts.notes.push(TableNote::SpansUnknown);
            drafts.push((lines[start][0].y, draft));
        }
        start = end;
    }
    drafts
}

fn inside(outer: &Grid, x: f32, y: f32) -> bool {
    let bounds = outer.bounds();
    bounds.x0 <= x && x < bounds.x1 && bounds.y0 <= y && y < bounds.y1
}

/// Finds the tables of one page and assigns every text to the innermost cell that holds it.
pub fn collect(
    page: u32,
    lines: Vec<Line>,
    fragments: Vec<Fragment>,
    overflow: bool,
    sink: &mut TableSink,
) {
    let source = TableSource {
        page: Some(page),
        ..TableSource::new(TableFormat::Pdf)
    };
    let too_large = TableIssueReason::Invalid(TableError::TooLarge);
    let lines = merged(lines);
    if overflow || lines.len() > MAX_LINES {
        sink.issue(Some(source), too_large);
        return;
    }
    let mut grids = Vec::new();
    for component in components(&lines) {
        match grid(&component) {
            Ok(found) => grids.extend(found),
            Err(reason) => sink.issue(Some(source.clone()), reason),
        }
    }
    grids.sort_by(|a, b| b.area().total_cmp(&a.area()));

    let mut drafts: Vec<Draft> = Vec::new();
    for (index, grid) in grids.iter().enumerate() {
        let mut draft = Draft::new(source.clone());
        let bounds = grid.bounds();
        draft.parts.bbox = Some(bounds);
        let centre = ((bounds.x0 + bounds.x1) / 2.0, (bounds.y0 + bounds.y1) / 2.0);
        draft.parent = (0..index).rev().find_map(|outer| {
            let cell = &grids[outer].cells[grids[outer].cell_containing(centre.0, centre.1)?];
            let area = cell.bbox?;
            let fits = area.x0 <= bounds.x0
                && bounds.x1 <= area.x1
                && area.y0 <= bounds.y0
                && bounds.y1 <= area.y1;
            fits.then_some((outer, cell.row, cell.col))
        });
        drafts.push(draft);
    }

    let mut texts: BTreeMap<(usize, usize), Vec<Fragment>> = BTreeMap::new();
    let mut outside = Vec::new();
    for fragment in fragments {
        if fragment.text.trim().is_empty() {
            continue;
        }
        let (x, y) = (fragment.x + 0.5, fragment.y + fragment.size * 0.3);
        let target = (0..grids.len()).rev().find_map(|index| {
            let grid = &grids[index];
            inside(grid, x, y).then(|| Some((index, grid.cell_containing(x, y)?)))?
        });
        match target {
            Some(target) => texts.entry(target).or_default().push(fragment),
            None => outside.push(fragment),
        }
    }
    for ((index, cell), fragments) in texts {
        let (row, col) = {
            let cell = &grids[index].cells[cell];
            (cell.row, cell.col)
        };
        if fragments.iter().any(|fragment| fragment.uncertain) {
            let note = TableNote::UncertainText { row, col };
            drafts[index].parts.notes.push(note);
        }
        grids[index].cells[cell].text = text_of(fragments);
    }
    let mut placed: Vec<(f32, Draft)> = drafts
        .into_iter()
        .zip(grids)
        .map(|(mut draft, grid)| {
            let top = grid.ys[0];
            draft.parts.cells = grid.cells;
            (top, draft)
        })
        .collect();
    placed.extend(aligned(&source, outside));
    sink.add(in_reading_order(placed));
}

/// Orders tables from top to bottom. A parent is never below its nested tables, so it stays first.
fn in_reading_order(placed: Vec<(f32, Draft)>) -> Vec<Draft> {
    let mut order: Vec<usize> = (0..placed.len()).collect();
    order.sort_by(|a, b| placed[*b].0.total_cmp(&placed[*a].0));
    let mut positions = vec![0; placed.len()];
    for (position, original) in order.iter().enumerate() {
        positions[*original] = position;
    }
    let mut drafts: Vec<(usize, Draft)> = placed
        .into_iter()
        .enumerate()
        .map(|(original, (_, mut draft))| {
            draft.parent = draft
                .parent
                .map(|(parent, row, col)| (positions[parent], row, col));
            (positions[original], draft)
        })
        .collect();
    drafts.sort_by_key(|(position, _)| *position);
    drafts.into_iter().map(|(_, draft)| draft).collect()
}
