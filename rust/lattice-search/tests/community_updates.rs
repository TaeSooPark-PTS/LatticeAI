//! Small updates have to be close to a partition of the whole graph, and much cheaper.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use lattice_search::communities::leiden::leiden_within;
use lattice_search::communities::{
    compute, leiden, modularity, summarize, update, CommunityInput, CommunityNode,
};

struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % limit as u64) as usize
    }
}

/// Topics of `size` notes that are linked closely, with one link in ten across topics.
struct Notes {
    rng: Rng,
    size: usize,
    input: CommunityInput,
}

impl Notes {
    fn new(count: usize, size: usize) -> Self {
        let mut notes = Self {
            rng: Rng(7),
            size,
            input: CommunityInput {
                workspace_id: "ws".into(),
                nodes: Vec::new(),
                edges: Vec::new(),
                shared_only: true,
            },
        };
        for id in 0..count {
            notes.input.nodes.push(note(id));
        }
        for id in 0..count {
            notes.link(id, id / size);
        }
        notes
    }

    fn link(&mut self, from: usize, topic: usize) {
        let count = self.input.nodes.len();
        for _ in 0..4 {
            let to = (topic * self.size + self.rng.below(self.size)).min(count - 1);
            self.connect(from, to);
        }
        if self.rng.below(5) < 2 {
            let to = self.rng.below(count);
            self.connect(from, to);
        }
    }

    fn connect(&mut self, a: usize, b: usize) {
        let edge = (a.min(b), a.max(b), 1.0);
        if a != b && !self.input.edges.contains(&edge) {
            self.input.edges.push(edge);
        }
    }

    fn add(&mut self) {
        let id = self.input.nodes.len();
        self.input.nodes.push(note(id));
        let topic = self.rng.below(id / self.size);
        self.link(id, topic);
    }

    fn unlink(&mut self) {
        let at = self.rng.below(self.input.edges.len());
        self.input.edges.swap_remove(at);
    }
}

fn note(id: usize) -> CommunityNode {
    CommunityNode {
        id: format!("n{id:06}"),
        title: format!("Note {id}"),
        node_type: "Document".into(),
        summary: String::new(),
    }
}

#[test]
fn many_small_updates_stay_close_to_a_full_partition() {
    let mut notes = Notes::new(2_000, 40);
    let mut result = compute(notes.input.clone(), "t0".into());
    for round in 1..=30 {
        for _ in 0..3 {
            notes.add();
            notes.unlink();
        }
        result = update(&result, notes.input.clone(), "t".into());
        assert_eq!(result.drift.updates, round);
    }
    let full = compute(notes.input.clone(), "t".into());
    println!(
        "after 30 updates: modularity {:.4}, full {:.4}, moved {} of {}, drifted {}",
        result.modularity_at(0),
        full.modularity_at(0),
        result.drift.moved,
        notes.input.nodes.len(),
        result.has_drifted()
    );
    assert!(full.modularity_at(0) - result.modularity_at(0) < 0.02);
    assert_eq!(result.digest, full.digest);
    let members: usize = result.at_level(0).map(|group| group.member_count).sum();
    assert_eq!(members, notes.input.nodes.len());
    for pair in result.levels.windows(2) {
        let mut parent = vec![None; pair[0].community_count];
        for (fine, coarse) in pair[0].assignment.iter().zip(&pair[1].assignment) {
            assert_eq!(*parent[*fine].get_or_insert(*coarse), *coarse);
        }
    }
}

#[test]
fn an_update_leaves_communities_it_does_not_touch_and_their_places() {
    let mut notes = Notes::new(1_000, 40);
    let before = compute(notes.input.clone(), "t0".into());
    notes.add();
    let after = update(&before, notes.input.clone(), "t1".into());
    let kept = before
        .at_level(0)
        .filter(|old| {
            after
                .at_level(0)
                .any(|new| new.community_id == old.community_id)
        })
        .count();
    assert!(kept + 8 >= before.levels[0].community_count, "{kept}");
    assert_eq!(before.positions[..], after.positions[..1_000]);
    assert!(!after.has_drifted());

    let mut renamed = notes.input.clone();
    renamed.nodes[3].title = "Zeppelin".into();
    renamed.nodes[3].summary = "zeppelin".into();
    let read_again = update(&after, renamed.clone(), "t2".into());
    let whole = summarize(
        &renamed,
        &renamed.graph(),
        &read_again.levels,
        &read_again.positions,
        &HashMap::new(),
    );
    assert_eq!(read_again.summaries, whole);

    let same = update(&after, notes.input.clone(), "t2".into());
    assert_eq!(same.levels, after.levels);
    assert_eq!(same.drift.moved, after.drift.moved);
}

#[test]
fn a_store_that_doubles_has_drifted() {
    let small = compute(Notes::new(200, 40).input, "t0".into());
    let grown = update(&small, Notes::new(400, 40).input, "t1".into());
    assert!(grown.has_drifted());
    assert!(!small.has_drifted());
}

#[test]
fn only_the_touched_part_of_a_large_store_is_partitioned_again() {
    let notes = Notes::new(10_000, 50);
    let graph = notes.input.graph();
    let started = Instant::now();
    let whole = leiden(&graph, 1.0);
    let full = started.elapsed();
    let touched = HashSet::from([whole[0], whole[5_000]]);
    let started = Instant::now();
    let again = leiden_within(&graph, &whole, &touched, 1.0);
    let part = started.elapsed();
    println!("10,000 notes: all {full:?}, two communities {part:?}");
    assert!(part * 3 < full, "{part:?} of {full:?}");
    assert!(modularity(&graph, &whole, 1.0) - modularity(&graph, &again, 1.0) < 0.001);
}
