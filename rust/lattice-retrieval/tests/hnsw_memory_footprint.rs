use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use lattice_search::hnsw::{load_snapshot, save_snapshot, NativeHnswGraph};
use rusqlite::Connection;

struct TrackingAlloc;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static SERIAL: Mutex<()> = Mutex::new(());

fn grew(bytes: usize) {
    let now = LIVE.fetch_add(bytes, Ordering::SeqCst) + bytes;
    PEAK.fetch_max(now, Ordering::SeqCst);
}

// SAFETY: Every method forwards to the System allocator with the caller's arguments unchanged, so System's GlobalAlloc guarantees carry over; the atomics never allocate.
unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grew(layout.size());
        // SAFETY: The caller upholds GlobalAlloc::alloc's contract for `layout`, which is passed through unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        grew(layout.size());
        // SAFETY: The caller upholds GlobalAlloc::alloc_zeroed's contract for `layout`, which is passed through unchanged.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
        // SAFETY: `ptr` was allocated by this allocator (which is System) with the same `layout`, per the caller's contract.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size >= layout.size() {
            grew(new_size - layout.size());
        } else {
            LIVE.fetch_sub(layout.size() - new_size, Ordering::SeqCst);
        }
        // SAFETY: `ptr` was allocated by System with `layout` and the caller guarantees `new_size` is valid for it.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: TrackingAlloc = TrackingAlloc;

fn live() -> usize {
    LIVE.load(Ordering::SeqCst)
}

fn reset_peak() -> usize {
    let now = live();
    PEAK.store(now, Ordering::SeqCst);
    now
}

fn peak() -> usize {
    PEAK.load(Ordering::SeqCst)
}

struct Lcg(u64);

impl Lcg {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

struct Footprint {
    nodes: usize,
    dim: usize,
    graph_bytes: usize,
    save_extra: usize,
    load_extra: usize,
}

fn measure(nodes: usize, dim: usize) -> Footprint {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Lcg(7);
    let rows: Vec<Vec<f32>> = (0..nodes)
        .map(|_| (0..dim).map(|_| rng.unit()).collect())
        .collect();
    let ids: Vec<(String, String)> = (0..nodes)
        .map(|i| (format!("chunk-{i:08}"), format!("{i:064x}")))
        .collect();
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(lattice_knowledge::graph_write::schema_v15::V15_SCHEMA_SQL)
        .unwrap();
    let before_build = live();
    let mut graph = NativeHnswGraph::new(dim);
    for ((id, hash), row) in ids.iter().zip(&rows) {
        graph.upsert(id.clone(), hash.clone(), row);
    }
    let graph_bytes = live() - before_build;
    let before_save = reset_peak();
    assert!(save_snapshot(&conn, "default", "m", "1|t|1", &graph).unwrap());
    let save_extra = peak() - before_save;
    let query: Vec<f64> = rows[nodes / 2].iter().map(|v| f64::from(*v)).collect();
    let expected = graph.query(&query, 10);
    drop(graph);
    let before_load = reset_peak();
    let stored = load_snapshot(&conn, "m", dim).unwrap().unwrap();
    let loaded_bytes = live() - before_load;
    let load_extra = peak() - before_load - loaded_bytes;
    assert_eq!(stored.graph.query(&query, 10), expected);
    assert_eq!(stored.graph.active_len(), nodes);
    Footprint {
        nodes,
        dim,
        graph_bytes,
        save_extra,
        load_extra,
    }
}

fn report(f: &Footprint) {
    let vector_bytes = f.nodes * f.dim * 4;
    eprintln!(
        "hnsw footprint nodes={} dim={} graph_bytes={} per_node={} overhead_per_node={} save_extra={} load_extra={}",
        f.nodes,
        f.dim,
        f.graph_bytes,
        f.graph_bytes / f.nodes,
        (f.graph_bytes - vector_bytes) / f.nodes,
        f.save_extra,
        f.load_extra
    );
}

const STREAM_BUDGET: usize = 512 * 1024;

#[test]
fn graph_and_snapshot_memory_footprint() {
    let f = measure(2_000, 128);
    report(&f);
    let vector_bytes = f.nodes * f.dim * 4;
    let overhead_per_node = (f.graph_bytes - vector_bytes) / f.nodes;
    assert!(
        overhead_per_node <= 480,
        "graph overhead regressed: {overhead_per_node} bytes per node"
    );
    assert!(
        f.save_extra <= STREAM_BUDGET,
        "snapshot save buffered {} bytes",
        f.save_extra
    );
    assert!(
        f.load_extra <= STREAM_BUDGET,
        "snapshot load buffered {} bytes",
        f.load_extra
    );
}

#[test]
#[ignore]
fn graph_and_snapshot_memory_footprint_at_scale() {
    let f = measure(20_000, 384);
    report(&f);
}
