use std::collections::BTreeMap;

use super::model::Area;

/// Most times that two formulas of one unfinished cycle may be compared.
const MAX_STEPS: u64 = 50_000_000;

/// The formula cells of a workbook, sorted by sheet, column and row.
///
/// An area then covers one run of neighbouring formulas per column, so a dependency on a whole
/// range takes one entry and not one per cell.
pub struct Graph {
    places: Vec<(usize, u32, u32)>,
    columns: BTreeMap<(usize, u32), (usize, usize)>,
    edges: Vec<Vec<(usize, usize)>>,
}

/// Formula groups in calculation order: inputs come before the formulas that use them.
pub struct Order {
    pub groups: Vec<Vec<usize>>,
    pub complete: bool,
}

/// Finds the next open position at or after a given one.
struct Skip(Vec<usize>);

impl Skip {
    fn new(length: usize) -> Self {
        Self((0..=length).collect())
    }

    fn next(&mut self, at: usize) -> usize {
        let mut root = at;
        while self.0[root] != root {
            root = self.0[root];
        }
        let mut step = at;
        while self.0[step] != root {
            step = std::mem::replace(&mut self.0[step], root);
        }
        root
    }

    fn close(&mut self, at: usize) {
        self.0[at] = at + 1;
    }
}

struct Frame {
    node: usize,
    edge: usize,
    at: usize,
}

impl Graph {
    /// `places` holds `(sheet, column, row)` and must be sorted.
    pub fn new(places: Vec<(usize, u32, u32)>) -> Self {
        let mut columns: BTreeMap<(usize, u32), (usize, usize)> = BTreeMap::new();
        for (index, (sheet, col, _)) in places.iter().enumerate() {
            columns
                .entry((*sheet, *col))
                .and_modify(|run| run.1 = index + 1)
                .or_insert((index, index + 1));
        }
        Self {
            edges: vec![Vec::new(); places.len()],
            places,
            columns,
        }
    }

    pub fn find(&self, sheet: usize, row: u32, col: u32) -> Option<usize> {
        self.places.binary_search(&(sheet, col, row)).ok()
    }

    pub fn connect(&mut self, node: usize, areas: &[Area]) {
        let mut runs = Vec::new();
        for area in areas {
            let first = (area.sheet, area.first_col);
            let last = (area.sheet, area.last_col);
            for (_, (from, to)) in self.columns.range(first..=last) {
                let column = &self.places[*from..*to];
                let start = from + column.partition_point(|place| place.2 < area.first_row);
                let end = from + column.partition_point(|place| place.2 <= area.last_row);
                if start < end {
                    runs.push((start, end));
                }
            }
        }
        runs.sort_unstable();
        runs.dedup();
        self.edges[node] = runs;
    }

    pub fn reads_itself(&self, node: usize) -> bool {
        self.edges[node]
            .iter()
            .any(|(start, end)| (*start..*end).contains(&node))
    }

    /// Groups formulas that depend on each other, with Tarjan's algorithm and no recursion.
    pub fn order(&self) -> Order {
        const NEW: usize = usize::MAX;
        let length = self.places.len();
        let mut found = vec![NEW; length];
        let mut low = vec![0; length];
        let mut open = Skip::new(length);
        let mut stack = Vec::new();
        let mut groups = Vec::new();
        let (mut count, mut steps, mut complete) = (0, 0u64, true);
        for root in 0..length {
            if found[root] != NEW {
                continue;
            }
            let mut frames = vec![Frame {
                node: root,
                edge: 0,
                at: 0,
            }];
            found[root] = count;
            low[root] = count;
            count += 1;
            stack.push(root);
            while let Some(frame) = frames.last_mut() {
                let node = frame.node;
                let mut child = None;
                while let Some((start, end)) = self.edges[node].get(frame.edge) {
                    let next = open.next(frame.at.max(*start));
                    if next >= *end || steps > MAX_STEPS {
                        frame.edge += 1;
                        frame.at = 0;
                        continue;
                    }
                    frame.at = next + 1;
                    if found[next] == NEW {
                        child = Some(next);
                        break;
                    }
                    steps += 1;
                    low[node] = low[node].min(found[next]);
                }
                complete &= steps <= MAX_STEPS;
                if let Some(next) = child {
                    found[next] = count;
                    low[next] = count;
                    count += 1;
                    stack.push(next);
                    frames.push(Frame {
                        node: next,
                        edge: 0,
                        at: 0,
                    });
                    continue;
                }
                frames.pop();
                if let Some(parent) = frames.last() {
                    low[parent.node] = low[parent.node].min(low[node]);
                }
                if low[node] == found[node] {
                    let at = stack.iter().rposition(|open| *open == node).unwrap_or(0);
                    let mut group = stack.split_off(at);
                    group.sort_unstable();
                    for member in &group {
                        open.close(*member);
                    }
                    groups.push(group);
                }
            }
        }
        Order { groups, complete }
    }

    /// The shortest closed path through the first formula of a group, in reading direction.
    pub fn cycle(&self, group: &[usize]) -> Vec<usize> {
        let Some(&start) = group.first() else {
            return Vec::new();
        };
        let reaches_start = |node: usize| {
            self.edges[node]
                .iter()
                .any(|(from, to)| (*from..*to).contains(&start))
        };
        let mut unseen = Skip::new(self.places.len());
        let mut parents = BTreeMap::from([(start, start)]);
        unseen.close(start);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(node) = queue.pop_front() {
            if reaches_start(node) {
                let mut path = vec![node];
                let mut at = node;
                while let Some(parent) = parents.get(&at).filter(|parent| **parent != at) {
                    at = *parent;
                    path.push(at);
                }
                path.reverse();
                return path;
            }
            for (from, to) in &self.edges[node] {
                let mut next = unseen.next(*from);
                while next < *to {
                    unseen.close(next);
                    if group.binary_search(&next).is_ok() {
                        parents.insert(next, node);
                        queue.push_back(next);
                    }
                    next = unseen.next(next);
                }
            }
        }
        group.to_vec()
    }
}
