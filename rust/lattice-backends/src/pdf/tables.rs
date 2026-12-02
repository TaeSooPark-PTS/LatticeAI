use std::collections::{BTreeMap, BTreeSet, HashMap};

use lattice_harness_api::perception::{BoundingBox, LayoutChar, RuledLine, TableGrid};

use super::text::{cluster_by, extract_text, extract_words, Word};

pub const SNAP_TOLERANCE: f32 = 3.0;
pub const JOIN_TOLERANCE: f32 = 3.0;
pub const EDGE_MIN_LENGTH: f32 = 3.0;
pub const EDGE_MIN_LENGTH_PREFILTER: f32 = 1.0;
pub const INTERSECTION_TOLERANCE: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub x0: f32,
    pub top: f32,
    pub x1: f32,
    pub bottom: f32,
    pub horizontal: bool,
}

impl Edge {
    pub fn length(&self) -> f32 {
        if self.horizontal {
            self.x1 - self.x0
        } else {
            self.bottom - self.top
        }
    }

    fn key(&self) -> [u32; 4] {
        [
            self.x0.to_bits(),
            self.top.to_bits(),
            self.x1.to_bits(),
            self.bottom.to_bits(),
        ]
    }

    pub fn from_rule(rule: &RuledLine) -> Edge {
        Edge {
            x0: rule.bbox.x0,
            top: rule.bbox.top,
            x1: rule.bbox.x1,
            bottom: rule.bbox.bottom,
            horizontal: rule.horizontal,
        }
    }
}

type Point = (u32, u32);

fn point(x: f32, y: f32) -> Point {
    (ordered(x), ordered(y))
}

fn ordered(value: f32) -> u32 {
    let bits = value.to_bits();
    if bits & 0x8000_0000 != 0 {
        !bits
    } else {
        bits | 0x8000_0000
    }
}

fn unordered(value: u32) -> f32 {
    if value & 0x8000_0000 != 0 {
        f32::from_bits(value & 0x7fff_ffff)
    } else {
        f32::from_bits(!value)
    }
}

fn snap(edges: Vec<Edge>, horizontal: bool) -> Vec<Edge> {
    let attr = |edge: &Edge| if horizontal { edge.top } else { edge.x0 };
    let mut out = Vec::with_capacity(edges.len());
    for cluster in cluster_by(&edges, attr, SNAP_TOLERANCE) {
        let average = cluster.iter().map(attr).sum::<f32>() / cluster.len() as f32;
        for mut edge in cluster {
            if horizontal {
                let shift = average - edge.top;
                edge.top += shift;
                edge.bottom += shift;
            } else {
                let shift = average - edge.x0;
                edge.x0 += shift;
                edge.x1 += shift;
            }
            out.push(edge);
        }
    }
    out
}

fn join_group(mut edges: Vec<Edge>, horizontal: bool) -> Vec<Edge> {
    let lo = |edge: &Edge| if horizontal { edge.x0 } else { edge.top };
    let hi = |edge: &Edge| if horizontal { edge.x1 } else { edge.bottom };
    edges.sort_by(|a, b| lo(a).total_cmp(&lo(b)));
    let mut joined: Vec<Edge> = Vec::with_capacity(edges.len());
    for edge in edges {
        match joined.last_mut() {
            Some(last) if lo(&edge) <= hi(last) + JOIN_TOLERANCE => {
                if hi(&edge) > hi(last) {
                    if horizontal {
                        last.x1 = edge.x1;
                    } else {
                        last.bottom = edge.bottom;
                    }
                }
            }
            _ => joined.push(edge),
        }
    }
    joined
}

pub fn merge_edges(edges: &[Edge]) -> Vec<Edge> {
    let vertical: Vec<Edge> = edges.iter().copied().filter(|e| !e.horizontal).collect();
    let horizontal: Vec<Edge> = edges.iter().copied().filter(|e| e.horizontal).collect();
    let mut snapped = snap(vertical, false);
    snapped.extend(snap(horizontal, true));
    let mut groups: BTreeMap<(bool, u32), Vec<Edge>> = BTreeMap::new();
    for edge in snapped {
        let at = if edge.horizontal { edge.top } else { edge.x0 };
        groups
            .entry((edge.horizontal, ordered(at)))
            .or_default()
            .push(edge);
    }
    groups
        .into_iter()
        .flat_map(|((horizontal, _), group)| join_group(group, horizontal))
        .filter(|edge| edge.length() >= EDGE_MIN_LENGTH)
        .collect()
}

struct Touching {
    vertical: BTreeSet<[u32; 4]>,
    horizontal: BTreeSet<[u32; 4]>,
}

fn intersections(edges: &[Edge]) -> BTreeMap<Point, Touching> {
    let mut vertical: Vec<&Edge> = edges.iter().filter(|e| !e.horizontal).collect();
    let mut horizontal: Vec<&Edge> = edges.iter().filter(|e| e.horizontal).collect();
    vertical.sort_by(|a, b| a.x0.total_cmp(&b.x0).then(a.top.total_cmp(&b.top)));
    horizontal.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.x0.total_cmp(&b.x0)));
    let tolerance = INTERSECTION_TOLERANCE;
    let mut out: BTreeMap<Point, Touching> = BTreeMap::new();
    for v in &vertical {
        for h in &horizontal {
            if v.top <= h.top + tolerance
                && v.bottom >= h.top - tolerance
                && v.x0 >= h.x0 - tolerance
                && v.x0 <= h.x1 + tolerance
            {
                let entry = out.entry(point(v.x0, h.top)).or_insert_with(|| Touching {
                    vertical: BTreeSet::new(),
                    horizontal: BTreeSet::new(),
                });
                entry.vertical.insert(v.key());
                entry.horizontal.insert(h.key());
            }
        }
    }
    out
}

fn connects(map: &BTreeMap<Point, Touching>, a: Point, b: Point) -> bool {
    let (Some(first), Some(second)) = (map.get(&a), map.get(&b)) else {
        return false;
    };
    (a.0 == b.0 && !first.vertical.is_disjoint(&second.vertical))
        || (a.1 == b.1 && !first.horizontal.is_disjoint(&second.horizontal))
}

type Cell = (Point, Point);

fn cells(map: &BTreeMap<Point, Touching>) -> Vec<Cell> {
    let points: Vec<Point> = map.keys().copied().collect();
    let mut out = Vec::new();
    for (index, pt) in points.iter().enumerate() {
        let rest = &points[index + 1..];
        let below: Vec<Point> = rest.iter().copied().filter(|p| p.0 == pt.0).collect();
        let right: Vec<Point> = rest.iter().copied().filter(|p| p.1 == pt.1).collect();
        'search: for below_pt in &below {
            if !connects(map, *pt, *below_pt) {
                continue;
            }
            for right_pt in &right {
                if !connects(map, *pt, *right_pt) {
                    continue;
                }
                let corner = (right_pt.0, below_pt.1);
                if map.contains_key(&corner)
                    && connects(map, corner, *right_pt)
                    && connects(map, corner, *below_pt)
                {
                    out.push((*pt, corner));
                    break 'search;
                }
            }
        }
    }
    out
}

fn corners(cell: &Cell) -> [Point; 4] {
    let ((x0, top), (x1, bottom)) = *cell;
    [(x0, top), (x0, bottom), (x1, top), (x1, bottom)]
}

fn group_cells(cells: Vec<Cell>) -> Vec<Vec<Cell>> {
    let mut remaining = cells;
    let mut tables: Vec<Vec<Cell>> = Vec::new();
    let mut current: Vec<Cell> = Vec::new();
    let mut seen: BTreeSet<Point> = BTreeSet::new();
    while !remaining.is_empty() {
        let before = current.len();
        let mut index = 0;
        while index < remaining.len() {
            let cell = remaining[index];
            let cell_corners = corners(&cell);
            if current.is_empty() || cell_corners.iter().any(|c| seen.contains(c)) {
                seen.extend(cell_corners);
                current.push(cell);
                remaining.remove(index);
            } else {
                index += 1;
            }
        }
        if current.len() == before {
            tables.push(std::mem::take(&mut current));
            seen.clear();
        }
    }
    if !current.is_empty() {
        tables.push(current);
    }
    tables.sort_by_key(|table| {
        table
            .iter()
            .map(|((x0, top), _)| (*top, *x0))
            .min()
            .unwrap_or((0, 0))
    });
    tables.into_iter().filter(|table| table.len() > 1).collect()
}

fn in_box(c: &LayoutChar, x0: f32, top: f32, x1: f32, bottom: f32) -> bool {
    let v_mid = (c.bbox.top + c.bbox.bottom) / 2.0;
    let h_mid = (c.bbox.x0 + c.bbox.x1) / 2.0;
    h_mid >= x0 && h_mid < x1 && v_mid >= top && v_mid < bottom
}

fn table_rows(table: &[Cell], chars: &[LayoutChar]) -> Vec<Vec<Option<String>>> {
    let xs: BTreeSet<u32> = table.iter().map(|((x0, _), _)| *x0).collect();
    let mut by_row: BTreeMap<u32, HashMap<u32, Cell>> = BTreeMap::new();
    for cell in table {
        by_row
            .entry(cell.0 .1)
            .or_default()
            .insert(cell.0 .0, *cell);
    }
    by_row
        .into_values()
        .map(|row| {
            let present: Vec<&Cell> = row.values().collect();
            let row_x0 = present
                .iter()
                .map(|c| unordered(c.0 .0))
                .fold(f32::MAX, f32::min);
            let row_top = present
                .iter()
                .map(|c| unordered(c.0 .1))
                .fold(f32::MAX, f32::min);
            let row_x1 = present
                .iter()
                .map(|c| unordered(c.1 .0))
                .fold(f32::MIN, f32::max);
            let row_bottom = present
                .iter()
                .map(|c| unordered(c.1 .1))
                .fold(f32::MIN, f32::max);
            let row_chars: Vec<LayoutChar> = chars
                .iter()
                .filter(|c| in_box(c, row_x0, row_top, row_x1, row_bottom))
                .cloned()
                .collect();
            xs.iter()
                .map(|x| {
                    row.get(x).map(|cell| {
                        let (x0, top) = (unordered(cell.0 .0), unordered(cell.0 .1));
                        let (x1, bottom) = (unordered(cell.1 .0), unordered(cell.1 .1));
                        let inside: Vec<LayoutChar> = row_chars
                            .iter()
                            .filter(|c| in_box(c, x0, top, x1, bottom))
                            .cloned()
                            .collect();
                        extract_text(&inside)
                    })
                })
                .collect()
        })
        .collect()
}

fn table_bbox(table: &[Cell]) -> BoundingBox {
    BoundingBox {
        x0: table
            .iter()
            .map(|c| unordered(c.0 .0))
            .fold(f32::MAX, f32::min),
        top: table
            .iter()
            .map(|c| unordered(c.0 .1))
            .fold(f32::MAX, f32::min),
        x1: table
            .iter()
            .map(|c| unordered(c.1 .0))
            .fold(f32::MIN, f32::max),
        bottom: table
            .iter()
            .map(|c| unordered(c.1 .1))
            .fold(f32::MIN, f32::max),
    }
}

pub fn find_ruled_tables(page: u32, rules: &[RuledLine], chars: &[LayoutChar]) -> Vec<TableGrid> {
    let edges: Vec<Edge> = rules
        .iter()
        .map(Edge::from_rule)
        .filter(|edge| edge.length() >= EDGE_MIN_LENGTH_PREFILTER)
        .collect();
    let merged = merge_edges(&edges);
    let map = intersections(&merged);
    group_cells(cells(&map))
        .into_iter()
        .map(|table| TableGrid {
            page,
            bbox: table_bbox(&table),
            rows: table_rows(&table, chars)
                .into_iter()
                .map(|row| row.into_iter().map(Option::unwrap_or_default).collect())
                .collect(),
            ruled: true,
        })
        .collect()
}

pub const MIN_ALIGNED_ROWS: usize = 3;
pub const MIN_ALIGNED_COLUMNS: usize = 2;
const COLUMN_GAP: f32 = 12.0;

fn column_gaps(line: &[Word]) -> Vec<f32> {
    line.windows(2)
        .filter(|pair| pair[1].bbox.x0 - pair[0].bbox.x1 >= COLUMN_GAP)
        .map(|pair| pair[1].bbox.x0)
        .collect()
}

fn split_columns(line: &[Word], starts: &[f32]) -> Vec<String> {
    let mut cells = vec![String::new(); starts.len() + 1];
    for word in line {
        let column = starts
            .iter()
            .filter(|start| word.bbox.x0 >= **start - 1.0)
            .count();
        let cell = &mut cells[column];
        if !cell.is_empty() {
            cell.push(' ');
        }
        cell.push_str(&word.text);
    }
    cells
}

pub fn find_aligned_tables(
    page: u32,
    chars: &[LayoutChar],
    excluded: &[BoundingBox],
) -> Vec<TableGrid> {
    let free: Vec<LayoutChar> = chars
        .iter()
        .filter(|c| {
            !excluded
                .iter()
                .any(|b| in_box(c, b.x0, b.top, b.x1, b.bottom))
        })
        .cloned()
        .collect();
    let mut lines: Vec<Vec<Word>> = cluster_by(&extract_words(&free), |w| w.bbox.top, 3.0);
    for line in &mut lines {
        line.sort_by(|a, b| a.bbox.x0.total_cmp(&b.bbox.x0));
    }
    let mut tables = Vec::new();
    let mut run: Vec<(Vec<Word>, Vec<f32>)> = Vec::new();
    let flush = |run: &mut Vec<(Vec<Word>, Vec<f32>)>, tables: &mut Vec<TableGrid>| {
        if run.len() >= MIN_ALIGNED_ROWS {
            let starts = run[0].1.clone();
            let mut bbox = run[0].0[0].bbox;
            for (line, _) in run.iter() {
                for word in line {
                    bbox = bbox.union(&word.bbox);
                }
            }
            tables.push(TableGrid {
                page,
                bbox,
                rows: run
                    .iter()
                    .map(|(line, _)| split_columns(line, &starts))
                    .collect(),
                ruled: false,
            });
        }
        run.clear();
    };
    for line in lines {
        let gaps = column_gaps(&line);
        let aligned = gaps.len() + 1 >= MIN_ALIGNED_COLUMNS
            && run.first().is_none_or(|(_, starts)| {
                starts.len() == gaps.len()
                    && starts.iter().zip(&gaps).all(|(a, b)| (a - b).abs() <= 6.0)
            });
        if aligned {
            run.push((line, gaps));
        } else {
            flush(&mut run, &mut tables);
            if gaps.len() + 1 >= MIN_ALIGNED_COLUMNS {
                run.push((line, gaps));
            }
        }
    }
    flush(&mut run, &mut tables);
    tables
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::tests::word_chars;

    fn rule(x0: f32, top: f32, x1: f32, bottom: f32, horizontal: bool) -> RuledLine {
        RuledLine {
            bbox: BoundingBox {
                x0,
                top,
                x1,
                bottom,
            },
            horizontal,
        }
    }

    fn grid(xs: &[f32], ys: &[f32]) -> Vec<RuledLine> {
        let mut rules = Vec::new();
        for y in ys {
            rules.push(rule(xs[0], *y, xs[xs.len() - 1], *y, true));
        }
        for x in xs {
            rules.push(rule(*x, ys[0], *x, ys[ys.len() - 1], false));
        }
        rules
    }

    #[test]
    fn a_ruled_grid_becomes_a_table_with_cell_text() {
        let rules = grid(&[100.0, 200.0, 300.0], &[100.0, 130.0, 160.0]);
        let mut chars = word_chars("Name", 110.0, 108.0);
        chars.extend(word_chars("Score", 210.0, 108.0));
        chars.extend(word_chars("Ada", 110.0, 138.0));
        chars.extend(word_chars("97", 210.0, 138.0));
        let tables = find_ruled_tables(1, &rules, &chars);
        assert_eq!(tables.len(), 1);
        assert_eq!(
            tables[0].rows,
            vec![vec!["Name", "Score"], vec!["Ada", "97"]]
        );
        assert!(tables[0].ruled);
        assert_eq!(tables[0].bbox.x0, 100.0);
        assert_eq!(tables[0].bbox.bottom, 160.0);
    }

    #[test]
    fn nearly_aligned_rules_snap_and_split_segments_join() {
        let mut rules = vec![
            rule(100.0, 100.0, 180.0, 100.0, true),
            rule(181.5, 101.2, 300.0, 101.2, true),
            rule(100.0, 160.0, 300.0, 160.0, true),
        ];
        for x in [100.0, 200.0, 301.0] {
            rules.push(rule(x, 100.0, x, 160.0, false));
        }
        let tables = find_ruled_tables(2, &rules, &[]);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].rows, vec![vec!["", ""]]);
    }

    #[test]
    fn a_lone_box_is_not_a_table() {
        let rules = grid(&[0.0, 50.0], &[0.0, 50.0]);
        assert!(find_ruled_tables(1, &rules, &[]).is_empty());
    }

    #[test]
    fn column_aligned_text_without_rules_reconstructs_rows() {
        let mut chars = Vec::new();
        for (row, (a, b, c)) in [
            ("City", "Pop", "Area"),
            ("Seoul", "9.7", "605"),
            ("Busan", "3.4", "770"),
        ]
        .iter()
        .enumerate()
        {
            let top = 100.0 + row as f32 * 20.0;
            chars.extend(word_chars(a, 50.0, top));
            chars.extend(word_chars(b, 150.0, top));
            chars.extend(word_chars(c, 250.0, top));
        }
        chars.extend(word_chars("Footnote", 50.0, 300.0));
        let tables = find_aligned_tables(1, &chars, &[]);
        assert_eq!(tables.len(), 1);
        assert_eq!(
            tables[0].rows,
            vec![
                vec!["City", "Pop", "Area"],
                vec!["Seoul", "9.7", "605"],
                vec!["Busan", "3.4", "770"]
            ]
        );
        assert!(!tables[0].ruled);
        let excluded = [tables[0].bbox];
        assert!(find_aligned_tables(1, &chars, &excluded).is_empty());
    }

    #[test]
    fn ordered_float_keys_round_trip() {
        for value in [-12.5f32, 0.0, 3.25, 1e6] {
            assert_eq!(unordered(ordered(value)), value);
        }
        assert!(ordered(-1.0) < ordered(1.0));
        assert!(ordered(2.0) < ordered(3.0));
    }
}
