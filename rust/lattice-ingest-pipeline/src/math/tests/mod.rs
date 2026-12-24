mod documents;
mod notations;
mod search;

use super::*;

/// Checks that a tree survives being written and read again.
fn stable(tree: &Node, origin: &str) {
    let latex = to_latex(tree);
    let (again, _) = parse_latex(&latex);
    assert_eq!(&again, tree, "{origin}\n{latex}");
}

/// A small deterministic generator, so that a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % limit
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}
