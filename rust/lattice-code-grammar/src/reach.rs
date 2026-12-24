//! Which names a Rust symbol can hold values of.
//!
//! A value reaches a function through a name the function mentions, or through the signatures
//! and fields of types it already holds. A method whose owner is outside that closure cannot be
//! the target of a call on an unknown value.

use std::collections::HashMap;

use crate::graph::{CodeGraph, SymbolId};
use crate::symbols::{Access, FileFacts, Reference, Symbol, SymbolKind};
use crate::CodeLanguage;

type Bits = Vec<u64>;

pub(crate) struct Reach<'g> {
    ids: HashMap<&'g str, usize>,
    /// Component of each name, and the names each component leads to.
    component: Vec<usize>,
    closure: Vec<Bits>,
    symbols: HashMap<SymbolId, Bits>,
}

fn merge(into: &mut Bits, from: &Bits) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= from;
    }
}

fn set(bits: &mut Bits, index: usize) {
    if let Some(word) = bits.get_mut(index / 64) {
        *word |= 1 << (index % 64);
    }
}

fn is_set(bits: &Bits, index: usize) -> bool {
    bits.get(index / 64)
        .is_some_and(|word| word & (1 << (index % 64)) != 0)
}

fn rust_facts(graph: &CodeGraph) -> impl Iterator<Item = (u32, &FileFacts)> {
    graph.files.iter().filter_map(|(file, entry)| {
        let facts = entry.facts.as_ref()?;
        (facts.language == CodeLanguage::Rust).then_some((*file, facts))
    })
}

/// The symbol and everything it is nested in.
fn enclosing(facts: &FileFacts, index: u32) -> impl Iterator<Item = &Symbol> {
    std::iter::successors(facts.symbols.get(index as usize), |symbol| {
        facts.symbols.get(symbol.parent? as usize)
    })
}

fn is_named(reference: &Reference) -> bool {
    reference.access != Access::Dot
}

impl<'g> Reach<'g> {
    pub(crate) fn new(graph: &'g CodeGraph) -> Self {
        let mut ids: HashMap<&'g str, usize> = HashMap::new();
        for name in graph.definitions.keys() {
            let next = ids.len();
            ids.insert(name, next);
        }
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
        for (_, facts) in rust_facts(graph) {
            for reference in facts.references.iter().filter(|found| is_named(found)) {
                let Some(target) = ids.get(reference.name.as_str()) else {
                    continue;
                };
                let Some(symbol) = facts.symbols.get(reference.from as usize) else {
                    continue;
                };
                let callable = matches!(symbol.kind, SymbolKind::Function | SymbolKind::Method);
                if symbol.kind.is_module() || (callable && !reference.interface) {
                    continue;
                }
                let owners = [symbol.container.as_deref(), symbol.implements.as_deref()];
                for owner in symbol.names().chain(owners.into_iter().flatten()) {
                    if let Some(owner) = ids.get(owner) {
                        edges[*owner].push(*target);
                    }
                }
            }
        }
        for targets in &mut edges {
            targets.sort_unstable();
            targets.dedup();
        }
        let (component, closure) = close(&edges);
        let mut reach = Self {
            ids,
            component,
            closure,
            symbols: HashMap::new(),
        };
        reach.collect(graph);
        reach
    }

    fn collect(&mut self, graph: &'g CodeGraph) {
        let words = self.ids.len().div_ceil(64);
        for (file, facts) in rust_facts(graph) {
            let mut direct: HashMap<u32, Bits> = HashMap::new();
            for reference in facts.references.iter().filter(|found| is_named(found)) {
                if let Some(found) = self.led_to(&reference.name) {
                    let bits = direct
                        .entry(reference.from)
                        .or_insert_with(|| vec![0; words]);
                    merge(bits, found);
                }
            }
            for index in (0u32..).take(facts.symbols.len()) {
                let mut bits = vec![0; words];
                let mut cursor = Some(index);
                while let Some(at) = cursor {
                    let Some(symbol) = facts.symbols.get(at as usize) else {
                        break;
                    };
                    if let (false, Some(found)) =
                        (symbol.kind.is_module() && at != index, direct.get(&at))
                    {
                        merge(&mut bits, found);
                    }
                    cursor = symbol.parent;
                }
                for symbol in enclosing(facts, index) {
                    let owners = [symbol.container.as_deref(), symbol.implements.as_deref()];
                    for owner in owners.into_iter().flatten() {
                        if let Some(found) = self.led_to(owner) {
                            merge(&mut bits, found);
                        }
                    }
                }
                self.symbols.insert(SymbolId { file, index }, bits);
            }
        }
    }

    fn led_to(&self, name: &str) -> Option<&Bits> {
        let id = self.ids.get(name)?;
        self.closure.get(*self.component.get(*id)?)
    }

    /// Whether code in `from` can hold a value whose methods come from `owner`.
    pub(crate) fn holds(&self, from: SymbolId, owner: &str) -> bool {
        match (self.symbols.get(&from), self.ids.get(owner)) {
            (Some(bits), Some(owner)) => is_set(bits, *owner),
            _ => false,
        }
    }
}

/// Condenses cycles and returns, for each component, every node it leads to.
fn close(edges: &[Vec<usize>]) -> (Vec<usize>, Vec<Bits>) {
    const NEW: usize = usize::MAX;
    let count = edges.len();
    let words = count.div_ceil(64);
    let mut order = vec![NEW; count];
    let mut low = vec![0; count];
    let mut component = vec![NEW; count];
    let mut closure: Vec<Bits> = Vec::new();
    let mut stack = Vec::new();
    let mut next = 0;
    for start in 0..count {
        if order[start] != NEW {
            continue;
        }
        let mut calls = vec![(start, 0)];
        while let Some((node, edge)) = calls.pop() {
            if edge == 0 {
                order[node] = next;
                low[node] = next;
                next += 1;
                stack.push(node);
            }
            if let Some(&target) = edges[node].get(edge) {
                calls.push((node, edge + 1));
                if order[target] == NEW {
                    calls.push((target, 0));
                } else if component[target] == NEW {
                    low[node] = low[node].min(order[target]);
                }
                continue;
            }
            if low[node] == order[node] {
                let mut bits = vec![0; words];
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    component[member] = closure.len();
                    set(&mut bits, member);
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                for member in members {
                    for &target in &edges[member] {
                        if let Some(found) = closure.get(component[target]) {
                            merge(&mut bits, found);
                        }
                    }
                }
                closure.push(bits);
            }
            if let Some(&(parent, _)) = calls.last() {
                low[parent] = low[parent].min(low[node]);
            }
        }
    }
    (component, closure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_share_one_closure() {
        let (component, closure) = close(&[vec![1], vec![2], vec![1, 3], vec![], vec![0]]);
        assert_eq!(component[1], component[2]);
        assert_ne!(component[0], component[1]);
        let from = |node: usize| {
            (0..5)
                .filter(|target| is_set(&closure[component[node]], *target))
                .collect::<Vec<_>>()
        };
        assert_eq!(from(4), [0, 1, 2, 3, 4]);
        assert_eq!(from(2), [1, 2, 3]);
        assert_eq!(from(3), [3]);
    }
}
