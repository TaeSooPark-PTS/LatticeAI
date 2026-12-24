//! Keeps every name once.

use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct Names {
    known: HashMap<Arc<str>, u32>,
    names: Vec<Arc<str>>,
}

impl Names {
    pub fn number(&mut self, name: &str) -> u32 {
        if let Some(number) = self.known.get(name) {
            return *number;
        }
        let name: Arc<str> = name.into();
        let number = self.names.len() as u32;
        self.names.push(name.clone());
        self.known.insert(name, number);
        number
    }

    pub fn name(&self, number: u32) -> &str {
        self.names
            .get(number as usize)
            .map_or("", |name| name.as_ref())
    }
}

/// The value below which this share of sorted values lies.
pub fn quantile(sorted: &[u64], share: f64) -> u64 {
    let place = (share * sorted.len() as f64).ceil() as usize;
    sorted
        .get(place.clamp(1, sorted.len().max(1)) - 1)
        .copied()
        .unwrap_or(0)
}
