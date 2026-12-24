//! A radix tree over blocks of prompt tokens.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;

/// Tokens per block. A block never changes once it is in the tree.
pub const BLOCK_TOKENS: usize = 128;

#[derive(Debug, Default)]
struct Node {
    holders: BTreeSet<usize>,
    children: HashMap<Box<[u32]>, Node>,
}

impl Node {
    fn insert(&mut self, holder: usize, tokens: &[u32]) {
        self.holders.insert(holder);
        let mut node = self;
        for block in tokens.as_chunks::<BLOCK_TOKENS>().0 {
            node = node.children.entry(block.as_slice().into()).or_default();
            node.holders.insert(holder);
        }
    }

    fn remove(&mut self, holder: usize, tokens: &[u32]) {
        self.holders.remove(&holder);
        let mut node = self;
        for block in tokens.as_chunks::<BLOCK_TOKENS>().0 {
            let Some(child) = node.children.get_mut(block.as_slice()) else {
                return;
            };
            child.holders.remove(&holder);
            if child.holders.is_empty() {
                node.children.remove(block.as_slice());
                return;
            }
            let Some(child) = node.children.get_mut(block.as_slice()) else {
                return;
            };
            node = child;
        }
    }

    fn blocks(&self) -> usize {
        self.children.values().map(|child| 1 + child.blocks()).sum()
    }
}

/// Which holders share how much of a prompt, kept apart by key.
///
/// Holders that start alike share the blocks they have in common, so looking one prompt up costs
/// its own length, whatever the number of holders.
#[derive(Debug)]
pub struct PrefixTree<K> {
    roots: HashMap<K, Node>,
}

impl<K> Default for PrefixTree<K> {
    fn default() -> Self {
        Self {
            roots: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash> PrefixTree<K> {
    pub fn insert(&mut self, key: K, holder: usize, tokens: &[u32]) {
        self.roots.entry(key).or_default().insert(holder, tokens);
    }

    pub fn remove(&mut self, key: &K, holder: usize, tokens: &[u32]) {
        let Some(root) = self.roots.get_mut(key) else {
            return;
        };
        root.remove(holder, tokens);
        if root.holders.is_empty() {
            self.roots.remove(key);
        }
    }

    /// Every holder under `key`, with the leading tokens it is known to share with `prompt`.
    pub fn sharing(&self, key: &K, prompt: &[u32]) -> BTreeMap<usize, usize> {
        let mut shared = BTreeMap::new();
        let Some(mut node) = self.roots.get(key) else {
            return shared;
        };
        shared.extend(node.holders.iter().map(|holder| (*holder, 0)));
        for (at, block) in prompt.as_chunks::<BLOCK_TOKENS>().0.iter().enumerate() {
            let Some(child) = node.children.get(block.as_slice()) else {
                break;
            };
            node = child;
            for holder in &node.holders {
                shared.insert(*holder, (at + 1) * BLOCK_TOKENS);
            }
        }
        shared
    }

    /// Distinct blocks held. A block that several holders share counts once.
    pub fn blocks(&self) -> usize {
        self.roots.values().map(Node::blocks).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(blocks: &[u32]) -> Vec<u32> {
        blocks
            .iter()
            .flat_map(|block| std::iter::repeat_n(*block, BLOCK_TOKENS))
            .collect()
    }

    #[test]
    fn prompts_that_start_alike_share_their_blocks() {
        let mut tree = PrefixTree::default();
        tree.insert("a", 0, &tokens(&[1, 2, 3]));
        tree.insert("a", 1, &tokens(&[1, 2, 4]));
        tree.insert("b", 2, &tokens(&[1, 2, 3]));
        assert_eq!(tree.blocks(), 4 + 3);
        let shared = tree.sharing(&"a", &tokens(&[1, 2, 4, 5]));
        assert_eq!(shared, BTreeMap::from([(0, 256), (1, 384)]));
        assert!(tree.sharing(&"c", &tokens(&[1])).is_empty());
    }

    #[test]
    fn a_removed_holder_leaves_only_what_others_hold() {
        let mut tree = PrefixTree::default();
        tree.insert("a", 0, &tokens(&[1, 2, 3]));
        tree.insert("a", 1, &tokens(&[1, 5]));
        tree.remove(&"a", 0, &tokens(&[1, 2, 3]));
        assert_eq!(tree.blocks(), 2);
        assert_eq!(
            tree.sharing(&"a", &tokens(&[1, 2, 3])),
            BTreeMap::from([(1, 128)])
        );
        tree.remove(&"a", 1, &tokens(&[1, 5]));
        assert_eq!(tree.blocks(), 0);
        assert!(tree.roots.is_empty());
    }

    #[test]
    fn a_prompt_shorter_than_a_block_is_still_found_by_its_key() {
        let mut tree = PrefixTree::default();
        tree.insert("a", 7, &[1, 2, 3]);
        assert_eq!(tree.sharing(&"a", &[1, 2]), BTreeMap::from([(7, 0)]));
    }
}
