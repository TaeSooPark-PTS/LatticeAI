use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use lattice_backends::runtime::prompt::BrandingNormalizer;
use lattice_harness::prompt::PromptCompiler;
use lattice_harness_api::model::{Role, ToolSpec};
use lattice_search::hnsw::arena::{VectorArena, VectorPrecision};
use serde_json::json;

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static MEASURE_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static COUNTING_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

// SAFETY: Every method forwards to the System allocator with the caller's arguments unchanged, so System's GlobalAlloc guarantees carry over; the counters never allocate.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ACTIVE.try_with(Cell::get).unwrap_or(false) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn measure<F: FnOnce()>(work: F) -> (usize, usize) {
    let _guard = MEASURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    ALLOC_BYTES.store(0, Ordering::SeqCst);
    COUNTING_ACTIVE.with(|active| active.set(true));
    work();
    COUNTING_ACTIVE.with(|active| active.set(false));
    (
        ALLOC_COUNT.load(Ordering::SeqCst),
        ALLOC_BYTES.load(Ordering::SeqCst),
    )
}

#[test]
fn steady_state_token_forwarding_is_at_most_one_alloc_per_token() {
    let mut normalizer = BrandingNormalizer::new();
    let chunks = [
        "Local ",
        "inference ",
        "runs ",
        "fast ",
        "on ",
        "unified ",
        "memory ",
        "devices. ",
    ];
    let tokens = 256usize;
    let mut emitted_bytes = 0usize;
    let (allocs, bytes) = measure(|| {
        for i in 0..tokens {
            let out = normalizer.push(chunks[i % chunks.len()]);
            emitted_bytes += out.len();
        }
        emitted_bytes += normalizer.finish().len();
    });
    assert!(emitted_bytes > 0);
    assert!(
        allocs <= tokens,
        "steady-state token forwarding exceeded 1 alloc/token: allocs={allocs}, bytes={bytes}"
    );
    assert_eq!(allocs, 0);
}

#[test]
fn agent_step_prompt_compile_stays_within_allocation_budget() {
    let tools = vec![
        ToolSpec {
            name: "read_file".into(),
            description: "Read a workspace file".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        },
        ToolSpec {
            name: "search_graph".into(),
            description: "Search the knowledge graph".into(),
            parameters: json!({"type": "object", "properties": {"query": {"type": "string"}}}),
        },
    ];
    let history = vec![
        (Role::User, "Summarize architecture changes".to_string()),
        (Role::Assistant, "Reading the workspace index.".to_string()),
    ];
    let (allocs, bytes) = measure(|| {
        let segments = PromptCompiler::build_agent_step_segments(
            "You are Lattice AI.",
            &tools,
            "workspace=default",
            &history,
            "step=3",
        );
        let compiled = PromptCompiler::compile_with_report(segments).expect("compile");
        assert!(!compiled.prefix_hash.is_empty());
    });
    assert!(
        allocs <= 512,
        "prompt compile allocation count exceeded budget: allocs={allocs}, bytes={bytes}"
    );
    assert!(
        bytes <= 128 * 1024,
        "prompt compile allocated bytes exceeded budget: allocs={allocs}, bytes={bytes}"
    );
}

#[test]
fn vector_arena_search_stays_within_allocation_budget() {
    let dim = 64;
    let mut rows = Vec::with_capacity(256);
    for id in 0..256usize {
        let mut vec_buf = vec![0.0f32; dim];
        for (j, slot) in vec_buf.iter_mut().enumerate() {
            *slot = (((id * 17 + j * 13) % 97) as f32 - 48.0) / 48.0;
        }
        rows.push(vec_buf);
    }
    let arena = VectorArena::from_f32_rows(dim, &rows, VectorPrecision::I8);
    let query = vec![0.25f32; dim];
    let (allocs, bytes) = measure(|| {
        let hits = arena.search_top_k(&query, 10, Some(&rows));
        assert_eq!(hits.len(), 10);
    });
    assert!(
        allocs <= 32,
        "vector arena search allocation count exceeded budget: allocs={allocs}, bytes={bytes}"
    );
    assert!(
        bytes <= 64 * 1024,
        "vector arena search bytes exceeded budget: allocs={allocs}, bytes={bytes}"
    );
}
