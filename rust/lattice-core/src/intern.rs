use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Symbol(pub u32);

impl Symbol {
    pub fn as_u32(self) -> u32 {
        self.0
    }

    pub fn as_usize(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Default)]
pub struct SymbolTable {
    to_id: HashMap<Arc<str>, Symbol>,
    strings: Vec<Arc<str>>,
}

impl SymbolTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            to_id: HashMap::with_capacity(cap),
            strings: Vec::with_capacity(cap),
        }
    }

    pub fn intern(&mut self, text: &str) -> Symbol {
        if let Some(&sym) = self.to_id.get(text) {
            return sym;
        }
        let id = u32::try_from(self.strings.len()).unwrap_or(u32::MAX);
        let sym = Symbol(id);
        let shared: Arc<str> = Arc::from(text);
        self.strings.push(Arc::clone(&shared));
        self.to_id.insert(shared, sym);
        sym
    }

    pub fn get(&self, text: &str) -> Option<Symbol> {
        self.to_id.get(text).copied()
    }

    pub fn resolve(&self, sym: Symbol) -> Option<&str> {
        self.strings.get(sym.as_usize()).map(Arc::as_ref)
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    pub fn heap_bytes(&self) -> usize {
        let str_bytes: usize = self.strings.iter().map(|s| s.len() + 16).sum();
        let vec_bytes = self.strings.capacity() * std::mem::size_of::<Arc<str>>();
        let map_bytes = self.to_id.capacity()
            * (std::mem::size_of::<Arc<str>>() + std::mem::size_of::<Symbol>() + 8);
        str_bytes + vec_bytes + map_bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CsrEdge {
    pub target: u32,
    pub relation: Symbol,
    pub weight: f32,
}

#[derive(Debug, Clone)]
pub struct CsrGraph {
    node_ids: Box<[Arc<str>]>,
    node_index: HashMap<Arc<str>, u32>,
    node_types: Box<[Symbol]>,
    offsets: Box<[u32]>,
    edges: Box<[CsrEdge]>,
    symbols: SymbolTable,
}

impl CsrGraph {
    pub fn from_triples(nodes: &[(&str, &str)], triples: &[(&str, &str, &str, f32)]) -> Self {
        let mut symbols = SymbolTable::new();
        let mut node_ids_vec: Vec<Arc<str>> = Vec::with_capacity(nodes.len());
        let mut node_index: HashMap<Arc<str>, u32> = HashMap::with_capacity(nodes.len());
        let mut node_types_vec: Vec<Symbol> = Vec::with_capacity(nodes.len());

        for &(id, kind) in nodes {
            if node_index.contains_key(id) {
                continue;
            }
            let idx = u32::try_from(node_ids_vec.len()).unwrap_or(u32::MAX);
            let shared: Arc<str> = Arc::from(id);
            node_ids_vec.push(Arc::clone(&shared));
            node_index.insert(shared, idx);
            node_types_vec.push(symbols.intern(kind));
        }

        let n = node_ids_vec.len();
        let mut adj: Vec<Vec<CsrEdge>> = vec![Vec::new(); n];
        for &(src, rel, dst, weight) in triples {
            let (Some(&s_idx), Some(&d_idx)) = (node_index.get(src), node_index.get(dst)) else {
                continue;
            };
            let rel_sym = symbols.intern(rel);
            if let Some(bucket) = adj.get_mut(s_idx as usize) {
                bucket.push(CsrEdge {
                    target: d_idx,
                    relation: rel_sym,
                    weight,
                });
            }
        }

        let mut offsets = Vec::with_capacity(n + 1);
        let total_edges: usize = adj.iter().map(Vec::len).sum();
        let mut edges = Vec::with_capacity(total_edges);
        offsets.push(0);
        for bucket in adj {
            edges.extend(bucket);
            offsets.push(u32::try_from(edges.len()).unwrap_or(u32::MAX));
        }

        Self {
            node_ids: node_ids_vec.into_boxed_slice(),
            node_index,
            node_types: node_types_vec.into_boxed_slice(),
            offsets: offsets.into_boxed_slice(),
            edges: edges.into_boxed_slice(),
            symbols,
        }
    }

    pub fn node_count(&self) -> usize {
        self.node_ids.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    pub fn node_index(&self, id: &str) -> Option<u32> {
        self.node_index.get(id).copied()
    }

    pub fn node_id(&self, idx: u32) -> Option<&str> {
        self.node_ids.get(idx as usize).map(Arc::as_ref)
    }

    pub fn node_type(&self, idx: u32) -> Option<&str> {
        let sym = *self.node_types.get(idx as usize)?;
        self.symbols.resolve(sym)
    }

    pub fn relation_name(&self, sym: Symbol) -> Option<&str> {
        self.symbols.resolve(sym)
    }

    pub fn neighbors(&self, idx: u32) -> &[CsrEdge] {
        let i = idx as usize;
        let (Some(&start), Some(&end)) = (self.offsets.get(i), self.offsets.get(i + 1)) else {
            return &[];
        };
        let start = start as usize;
        let end = (end as usize).min(self.edges.len());
        if start <= end {
            &self.edges[start..end]
        } else {
            &[]
        }
    }

    pub fn symbols(&self) -> &SymbolTable {
        &self.symbols
    }

    pub fn heap_bytes(&self) -> usize {
        let ids: usize = self.node_ids.iter().map(|s| s.len() + 16).sum();
        let types = self.node_types.len() * std::mem::size_of::<Symbol>();
        let offsets = self.offsets.len() * std::mem::size_of::<u32>();
        let edges = self.edges.len() * std::mem::size_of::<CsrEdge>();
        ids + types + offsets + edges + self.symbols.heap_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_table_interns_and_deduplicates_strings() {
        let mut table = SymbolTable::new();
        let a = table.intern("Document");
        let b = table.intern("Concept");
        let a2 = table.intern("Document");
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(table.len(), 2);
        assert_eq!(table.resolve(a), Some("Document"));
        assert_eq!(table.resolve(b), Some("Concept"));
        assert_eq!(table.get("missing"), None);
    }

    #[test]
    fn csr_graph_stores_typed_nodes_and_edges_compactly() {
        let nodes = [("n1", "Document"), ("n2", "Concept"), ("n3", "Concept")];
        let edges = [
            ("n1", "MENTIONS", "n2", 0.9),
            ("n1", "MENTIONS", "n3", 0.7),
            ("n2", "RELATED_TO", "n3", 0.5),
        ];
        let graph = CsrGraph::from_triples(&nodes, &edges);
        assert_eq!(graph.node_count(), 3);
        assert_eq!(graph.edge_count(), 3);
        let n1 = graph.node_index("n1").expect("n1");
        assert_eq!(graph.node_type(n1), Some("Document"));
        let n1_edges = graph.neighbors(n1);
        assert_eq!(n1_edges.len(), 2);
        assert_eq!(graph.relation_name(n1_edges[0].relation), Some("MENTIONS"));
        assert_eq!(graph.node_id(n1_edges[1].target), Some("n3"));
        assert!(graph.heap_bytes() > 0);
    }
}
