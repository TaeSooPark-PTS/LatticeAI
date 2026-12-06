use super::graph::{MAX_NEIGHBORS, MAX_NEIGHBORS_LAYER0};
use super::rows::BlockRows;

const NO_UPPER: u32 = u32::MAX;

pub(super) fn layer_cap(layer: usize) -> usize {
    if layer == 0 {
        MAX_NEIGHBORS_LAYER0
    } else {
        MAX_NEIGHBORS
    }
}

pub(super) struct NeighborLinks {
    base: BlockRows<u32>,
    base_lens: Vec<u8>,
    upper_of: Vec<u32>,
    upper: Vec<Vec<Vec<u32>>>,
}

impl NeighborLinks {
    pub(super) fn with_capacity(slots: usize) -> Self {
        Self {
            base: BlockRows::new(MAX_NEIGHBORS_LAYER0),
            base_lens: Vec::with_capacity(slots),
            upper_of: Vec::with_capacity(slots),
            upper: Vec::new(),
        }
    }

    pub(super) fn add_node(&mut self, level: usize) {
        self.base.push_default_row();
        self.base_lens.push(0);
        if level == 0 {
            self.upper_of.push(NO_UPPER);
            return;
        }
        let index = u32::try_from(self.upper.len()).unwrap_or(NO_UPPER);
        self.upper_of.push(index);
        if index != NO_UPPER {
            self.upper.push(
                (0..level)
                    .map(|_| Vec::with_capacity(MAX_NEIGHBORS))
                    .collect(),
            );
        }
    }

    fn upper_layer(&self, slot: usize, layer: usize) -> Option<&Vec<u32>> {
        let index = *self.upper_of.get(slot)?;
        if index == NO_UPPER {
            return None;
        }
        self.upper.get(index as usize)?.get(layer.checked_sub(1)?)
    }

    fn upper_layer_mut(&mut self, slot: usize, layer: usize) -> Option<&mut Vec<u32>> {
        let index = *self.upper_of.get(slot)?;
        if index == NO_UPPER {
            return None;
        }
        self.upper
            .get_mut(index as usize)?
            .get_mut(layer.checked_sub(1)?)
    }

    pub(super) fn has_layer(&self, slot: usize, layer: usize) -> bool {
        if layer == 0 {
            slot < self.base_lens.len()
        } else {
            self.upper_layer(slot, layer).is_some()
        }
    }

    pub(super) fn get(&self, slot: usize, layer: usize) -> &[u32] {
        if layer == 0 {
            let len = self.base_lens.get(slot).copied().unwrap_or(0) as usize;
            return self.base.row(slot).get(..len).unwrap_or(&[]);
        }
        self.upper_layer(slot, layer).map_or(&[], Vec::as_slice)
    }

    pub(super) fn push(&mut self, slot: usize, layer: usize, neighbor: u32) -> bool {
        if layer == 0 {
            let Some(len) = self.base_lens.get_mut(slot) else {
                return false;
            };
            let at = *len as usize;
            if at >= MAX_NEIGHBORS_LAYER0 {
                return false;
            }
            let Some(cell) = self.base.get_mut(slot).and_then(|row| row.get_mut(at)) else {
                return false;
            };
            *cell = neighbor;
            *len += 1;
            return true;
        }
        match self.upper_layer_mut(slot, layer) {
            Some(links) if links.len() < MAX_NEIGHBORS => {
                links.push(neighbor);
                true
            }
            _ => false,
        }
    }

    pub(super) fn set(&mut self, slot: usize, layer: usize, neighbors: &[u32]) -> bool {
        if neighbors.len() > layer_cap(layer) {
            return false;
        }
        if layer == 0 {
            let (Some(len), Some(row)) = (self.base_lens.get_mut(slot), self.base.get_mut(slot))
            else {
                return false;
            };
            row[..neighbors.len()].copy_from_slice(neighbors);
            *len = neighbors.len() as u8;
            return true;
        }
        let Some(links) = self.upper_layer_mut(slot, layer) else {
            return false;
        };
        links.clear();
        links.extend_from_slice(neighbors);
        true
    }

    pub(super) fn heap_bytes(&self) -> usize {
        let upper: usize = self
            .upper
            .iter()
            .map(|layers| {
                layers.capacity() * std::mem::size_of::<Vec<u32>>()
                    + layers
                        .iter()
                        .map(|links| links.capacity() * 4)
                        .sum::<usize>()
            })
            .sum();
        self.base.heap_bytes()
            + self.base_lens.capacity()
            + self.upper_of.capacity() * 4
            + self.upper.capacity() * std::mem::size_of::<Vec<Vec<u32>>>()
            + upper
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_rows_are_fixed_width_and_refuse_overflow() {
        let mut links = NeighborLinks::with_capacity(2);
        links.add_node(0);
        links.add_node(2);
        for n in 0..MAX_NEIGHBORS_LAYER0 as u32 {
            assert!(links.push(1, 0, n));
        }
        assert!(!links.push(1, 0, 99));
        assert_eq!(links.get(1, 0).len(), MAX_NEIGHBORS_LAYER0);
        assert!(links.get(0, 0).is_empty());
        assert!(links.set(0, 0, &[1, 7]));
        assert_eq!(links.get(0, 0), &[1, 7]);
        assert_eq!(links.get(1, 0)[0], 0);
        let over = [0u32; MAX_NEIGHBORS_LAYER0 + 1];
        assert!(!links.set(0, 0, &over));
    }

    #[test]
    fn upper_layers_exist_only_up_to_the_node_level() {
        let mut links = NeighborLinks::with_capacity(0);
        links.add_node(0);
        links.add_node(2);
        assert!(links.has_layer(0, 0));
        assert!(!links.has_layer(0, 1));
        assert!(links.has_layer(1, 2));
        assert!(!links.has_layer(1, 3));
        assert!(!links.has_layer(5, 0));
        assert!(!links.push(0, 1, 1));
        assert!(!links.set(0, 1, &[1]));
        assert!(links.set(1, 2, &[0]));
        assert!(links.push(1, 1, 0));
        assert_eq!(links.get(1, 2), &[0]);
        assert_eq!(links.get(1, 1), &[0]);
        assert!(links.get(0, 1).is_empty());
        assert!(links.get(9, 0).is_empty());
        for n in 1..MAX_NEIGHBORS as u32 {
            assert!(links.push(1, 1, n));
        }
        assert!(!links.push(1, 1, 99));
        assert!(!links.set(1, 1, &[0u32; MAX_NEIGHBORS + 1]));
        assert!(links.heap_bytes() >= 2 * MAX_NEIGHBORS_LAYER0 * 4);
    }
}
