//! Puts the spans of a trace into a tree and finds out where the time went.

use std::collections::{HashMap, HashSet};

use crate::model::{Span, SpanId};

/// A span in its tree. Spans are named by their place in the list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub depth: usize,
    /// Time in which no child ran.
    pub alone: u64,
    /// Time in which the end of the trace waited for this span itself.
    pub critical: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// All spans, every parent before its children.
    pub order: Vec<usize>,
    pub roots: Vec<usize>,
    /// Spans whose parent is not there.
    pub orphans: usize,
    /// Spans that are their own ancestor.
    pub circles: usize,
    /// Parts of the longest path, from the start on.
    pub path: Vec<(usize, u64, u64)>,
}

/// The spans must be sorted by their start.
pub fn grow(spans: &[Span]) -> Tree {
    let mut places: HashMap<SpanId, usize> = HashMap::new();
    for (place, span) in spans.iter().enumerate() {
        places.entry(span.id).or_insert(place);
    }
    let mut tree = Tree {
        nodes: vec![Node::default(); spans.len()],
        ..Tree::default()
    };
    for (place, span) in spans.iter().enumerate() {
        if span.parent.is_none() {
            tree.roots.push(place);
            continue;
        }
        match places.get(&span.parent) {
            Some(parent) if *parent != place => {
                tree.nodes[place].parent = Some(*parent);
                tree.nodes[*parent].children.push(place);
            }
            Some(_) => {
                tree.circles += 1;
                tree.roots.push(place);
            }
            None => {
                tree.orphans += 1;
                tree.roots.push(place);
            }
        }
    }
    let mut seen = HashSet::new();
    for root in tree.roots.clone() {
        walk(&mut tree, root, &mut seen);
    }
    for place in 0..spans.len() {
        if seen.contains(&place) {
            continue;
        }
        // WHY: only spans in a circle are not under a root, so the circle is cut at the first one.
        tree.circles += 1;
        if let Some(parent) = tree.nodes[place].parent.take() {
            tree.nodes[parent].children.retain(|child| *child != place);
        }
        tree.roots.push(place);
        walk(&mut tree, place, &mut seen);
    }
    for place in 0..spans.len() {
        tree.nodes[place].alone = alone(spans, &tree.nodes[place].children, &spans[place]);
    }
    let longest = tree
        .roots
        .iter()
        .copied()
        .max_by_key(|root| (spans[*root].duration(), std::cmp::Reverse(*root)));
    if let Some(root) = longest {
        critical(spans, &mut tree, root);
    }
    tree
}

fn walk(tree: &mut Tree, root: usize, seen: &mut HashSet<usize>) {
    let mut stack = vec![(root, 0)];
    while let Some((place, depth)) = stack.pop() {
        if !seen.insert(place) {
            continue;
        }
        tree.order.push(place);
        tree.nodes[place].depth = depth;
        stack.extend(
            tree.nodes[place]
                .children
                .iter()
                .rev()
                .map(|child| (*child, depth + 1)),
        );
    }
}

/// The time of a span without the parts in which a child ran. Children come sorted by start.
fn alone(spans: &[Span], children: &[usize], span: &Span) -> u64 {
    let mut covered = 0;
    let mut until = span.start;
    for child in children {
        let start = spans[*child].start.max(until);
        let end = spans[*child].end.min(span.end);
        if end > start {
            covered += end - start;
            until = end;
        }
    }
    span.duration() - covered.min(span.duration())
}

/// Goes back from the end of a span: what ran last is what the end waited for.
fn critical(spans: &[Span], tree: &mut Tree, root: usize) {
    enum Step {
        Enter(usize, u64),
        Part(usize, u64, u64),
    }
    let mut steps = vec![Step::Enter(root, u64::MAX)];
    while let Some(step) = steps.pop() {
        match step {
            Step::Part(place, from, to) => {
                tree.nodes[place].critical += to - from;
                tree.path.push((place, from, to));
            }
            Step::Enter(place, until) => {
                let span = &spans[place];
                let mut now = span.end.min(until);
                let mut children = tree.nodes[place].children.clone();
                children.sort_by_key(|child| std::cmp::Reverse(spans[*child].end));
                let mut next = Vec::new();
                for child in children {
                    let (start, end) = (spans[child].start.max(span.start), spans[child].end);
                    let end = end.min(now);
                    if end <= start {
                        continue;
                    }
                    if end < now {
                        next.push(Step::Part(place, end, now));
                    }
                    next.push(Step::Enter(child, end));
                    now = start;
                }
                if now > span.start {
                    next.push(Step::Part(place, span.start, now));
                }
                steps.extend(next.into_iter().rev());
            }
        }
    }
    tree.path.reverse();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(id: u64, parent: u64, start: u64, end: u64) -> Span {
        Span {
            id: SpanId(id),
            parent: SpanId(parent),
            start,
            end,
            ..Span::default()
        }
    }

    #[test]
    fn the_time_goes_to_those_who_used_it() {
        let spans = [
            span(1, 0, 0, 100),
            span(2, 1, 10, 40),
            span(3, 1, 20, 90),
            span(4, 3, 30, 50),
            span(5, 1, 95, 130),
        ];
        let tree = grow(&spans);
        assert_eq!(tree.order, [0, 1, 2, 3, 4]);
        let alone: Vec<u64> = tree.nodes.iter().map(|node| node.alone).collect();
        assert_eq!(alone, [15, 30, 50, 20, 35]);
        assert_eq!(
            tree.path,
            [
                (0, 0, 10),
                (1, 10, 20),
                (2, 20, 30),
                (3, 30, 50),
                (2, 50, 90),
                (0, 90, 95),
                (4, 95, 100)
            ]
        );
        assert_eq!(
            tree.nodes.iter().map(|node| node.critical).sum::<u64>(),
            100
        );
    }

    #[test]
    fn broken_traces_still_become_trees() {
        let circle = [
            span(1, 3, 0, 10),
            span(2, 1, 1, 9),
            span(3, 2, 2, 8),
            span(4, 4, 3, 5),
            span(5, 99, 4, 6),
        ];
        let tree = grow(&circle);
        assert_eq!((tree.circles, tree.orphans), (2, 1));
        let mut order = tree.order;
        order.sort_unstable();
        assert_eq!(order, [0, 1, 2, 3, 4]);

        let deep: Vec<Span> = (0..200_000)
            .map(|id| span(id + 1, id, id, 400_000 - id))
            .collect();
        let tree = grow(&deep);
        assert_eq!(tree.nodes[199_999].depth, 199_999);
        assert_eq!(
            tree.nodes.iter().map(|node| node.critical).sum::<u64>(),
            400_000
        );
    }
}
