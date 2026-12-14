pub(super) struct VisitedSlots {
    words: Vec<u64>,
}

impl VisitedSlots {
    pub(super) fn with_slots(slots: usize) -> Self {
        Self {
            words: vec![0; slots.div_ceil(64)],
        }
    }

    pub(super) fn insert(&mut self, slot: usize) -> bool {
        let word = slot / 64;
        if word >= self.words.len() {
            self.words.resize(word + 1, 0);
        }
        let bit = 1u64 << (slot % 64);
        let fresh = self.words[word] & bit == 0;
        self.words[word] |= bit;
        fresh
    }
}

#[cfg(test)]
mod tests {
    use super::VisitedSlots;

    #[test]
    fn a_slot_is_fresh_only_the_first_time_and_the_set_grows_past_its_hint() {
        let mut visited = VisitedSlots::with_slots(10);
        assert!(visited.insert(3));
        assert!(!visited.insert(3));
        assert!(visited.insert(63));
        assert!(visited.insert(64));
        assert!(visited.insert(1000));
        assert!(!visited.insert(1000));
        assert!(!visited.insert(64));
    }
}
