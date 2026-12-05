use lattice_resource::{ConsumerClass, MemoryConsumer, PressureLevel};

use super::cache;

pub struct GlobalHnswMemoryConsumer;

fn evict_largest(target_bytes: u64) -> u64 {
    let mut guard = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut sized: Vec<_> = guard
        .iter()
        .map(|(key, cached)| (cached.graph.heap_bytes() as u64, key.clone()))
        .collect();
    sized.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let mut freed = 0u64;
    for (bytes, key) in sized {
        if freed >= target_bytes {
            break;
        }
        if guard.remove(&key).is_some() {
            freed = freed.saturating_add(bytes);
        }
    }
    freed
}

impl MemoryConsumer for GlobalHnswMemoryConsumer {
    fn name(&self) -> &'static str {
        "native_hnsw_cache"
    }

    fn class(&self) -> ConsumerClass {
        ConsumerClass::VectorIndex
    }

    fn resident_bytes(&self) -> u64 {
        super::resident_bytes() as u64
    }

    fn reclaimable_bytes(&self) -> u64 {
        self.resident_bytes()
    }

    fn reclaim(&self, target_bytes: u64, level: PressureLevel) -> u64 {
        if level < PressureLevel::L2Warning || target_bytes == 0 {
            return 0;
        }
        let target = if level >= PressureLevel::L4Critical {
            u64::MAX
        } else {
            target_bytes
        };
        evict_largest(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_hnsw::query_native_hnsw;

    #[test]
    fn the_cache_reports_its_graphs_and_evicts_them_under_pressure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("brain.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE vector_embeddings (item_id TEXT, text_hash TEXT, embedding BLOB,
             indexed_at TEXT, embedding_model TEXT, embedding_dim INTEGER)",
        )
        .unwrap();
        let blob: Vec<u8> = [1.0f32, 0.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        conn.execute(
            "INSERT INTO vector_embeddings VALUES ('only', 'h', ?1, 't', 'evict-test', 3)",
            [blob],
        )
        .unwrap();
        let consumer = GlobalHnswMemoryConsumer;
        assert_eq!(consumer.name(), "native_hnsw_cache");
        assert_eq!(consumer.class(), ConsumerClass::VectorIndex);
        assert_eq!(consumer.reclaim(1, PressureLevel::L1Caution), 0);
        assert_eq!(consumer.reclaim(0, PressureLevel::L4Critical), 0);
        let (hits, size) = query_native_hnsw(&conn, "evict-test", 3, &[1.0, 0.0, 0.0], 3).unwrap();
        assert_eq!((hits, size), (vec!["only".to_string()], 1));
        let key_present = || {
            cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .keys()
                .any(|(_, model, _)| model == "evict-test")
        };
        assert!(key_present());
        assert!(consumer.resident_bytes() >= 3 * 4);
        assert_eq!(consumer.reclaimable_bytes(), consumer.resident_bytes());
        consumer.reclaim(1, PressureLevel::L4Critical);
        assert!(!key_present());
    }
}
