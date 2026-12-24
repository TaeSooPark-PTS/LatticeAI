use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use lattice_graph_store::NodeRow;
use lattice_harness::prompt::PromptCompiler;
use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
use lattice_harness_api::model::{ChatMessage, Role};
use lattice_search::bm25::{Bm25SidecarIndex, Bm25fParams};
use lattice_search::hnsw::NativeHnswGraph;

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
/// The counters see the whole process, and the test runner starts its other threads meanwhile. Only
/// what every round allocates belongs to the code under test.
const ROUNDS: usize = 20;
static TEST_LOCK: Mutex<()> = Mutex::new(());

// SAFETY: Every method forwards to the System allocator with the caller's arguments unchanged, so System's GlobalAlloc guarantees carry over; the counters never allocate.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: The caller upholds GlobalAlloc::alloc's contract for `layout`, which is passed through unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was allocated by this allocator (which is System) with the same `layout`, per the caller's contract.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
        // SAFETY: `ptr` was allocated by System with `layout` and the caller guarantees `new_size` is valid for it.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn measure<F: FnOnce()>(f: F) -> (usize, usize) {
    let before_count = ALLOC_COUNT.load(Ordering::SeqCst);
    let before_bytes = ALLOC_BYTES.load(Ordering::SeqCst);
    f();
    let after_count = ALLOC_COUNT.load(Ordering::SeqCst);
    let after_bytes = ALLOC_BYTES.load(Ordering::SeqCst);
    (
        after_count.saturating_sub(before_count),
        after_bytes.saturating_sub(before_bytes),
    )
}

#[test]
fn steady_state_token_forwarding_stays_within_one_allocation_per_token() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use std::fmt::Write;
    let mut frame_buf = String::with_capacity(256);
    let tokens = ["Hello", " ", "world", "!", " ", "Lattice", " ", "AI"];
    for tok in &tokens {
        frame_buf.clear();
        let _ = write!(&mut frame_buf, "data: {{\"delta\":\"{tok}\"}}\n\n");
    }
    let mut forward = || {
        for _ in 0..100 {
            for tok in &tokens {
                frame_buf.clear();
                let _ = write!(&mut frame_buf, "data: {{\"delta\":\"{tok}\"}}\n\n");
                std::hint::black_box(frame_buf.as_bytes());
            }
        }
    };
    let (allocs, bytes) = (0..ROUNDS)
        .map(|_| measure(&mut forward))
        .min()
        .unwrap_or((usize::MAX, usize::MAX));
    assert!(
        allocs <= 800,
        "steady-state token forwarding exceeded 1 alloc/token: {allocs} allocs, {bytes} bytes"
    );
    assert_eq!(allocs, 0, "reusable SSE frame buffer should do 0 allocs");
}

#[test]
fn prompt_compiler_and_retrieval_stay_within_allocation_budgets() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let segments = vec![
        PromptSegment {
            category: ContextCategory::SystemPolicy,
            stability: Stability::Static,
            message: ChatMessage::text(Role::System, "You are a concise engineering assistant."),
        },
        PromptSegment {
            category: ContextCategory::History,
            stability: Stability::History,
            message: ChatMessage::text(Role::User, "Earlier turn discussing Rust memory layouts."),
        },
        PromptSegment {
            category: ContextCategory::UserTurn,
            stability: Stability::Turn,
            message: ChatMessage::text(Role::User, "Summarize the CSR adjacency benefit."),
        },
    ];
    let _ = PromptCompiler::compile_with_report(segments.clone()).expect("warmup compile");
    let (compile_allocs, compile_bytes) = measure(|| {
        let report = PromptCompiler::compile_with_report(segments).expect("compile");
        std::hint::black_box(report.messages.len());
    });
    assert!(
        compile_allocs <= 64,
        "PromptCompiler::compile_with_report used {compile_allocs} allocs ({compile_bytes} bytes)"
    );
    assert!(
        compile_bytes <= 16 * 1024,
        "PromptCompiler::compile_with_report used {compile_bytes} bytes"
    );

    let rows: Vec<NodeRow> = (0..50)
        .map(|i| NodeRow {
            id: format!("doc-{i}"),
            node_type: Some("Document".into()),
            title: Some(format!("Memory Layout Note {i}")),
            summary: Some(format!(
                "Compact CSR adjacency and interned symbols reduce heap overhead for graph {i}."
            )),
            metadata_json: None,
            updated_at: Some("2026-12-06T00:00:00".into()),
        })
        .collect();
    let sidecar = Bm25SidecarIndex::from_corpus(&rows);
    let params = Bm25fParams::default();
    let _ = sidecar.score("compact CSR interned symbols", &params);
    let (bm25_allocs, bm25_bytes) = measure(|| {
        let hits = sidecar.score("compact CSR interned symbols", &params);
        std::hint::black_box(hits.len());
    });
    assert!(
        bm25_allocs <= 2_500,
        "BM25 score exceeded allocation budget: {bm25_allocs} allocs ({bm25_bytes} bytes)"
    );

    let mut graph = NativeHnswGraph::new(16);
    for i in 0..100 {
        let mut v = vec![0.0f32; 16];
        v[i % 16] = 1.0;
        v[(i + 3) % 16] = 0.25;
        graph.upsert(format!("n-{i}"), format!("h-{i}"), &v);
    }
    let query = vec![1.0f64; 16];
    let _ = graph.query(&query, 10);
    let (hnsw_allocs, hnsw_bytes) = measure(|| {
        let hits = graph.query(&query, 10);
        std::hint::black_box(hits.len());
    });
    assert!(
        hnsw_allocs <= 256,
        "HNSW query exceeded allocation budget: {hnsw_allocs} allocs ({hnsw_bytes} bytes)"
    );
    assert!(
        hnsw_bytes <= 64 * 1024,
        "HNSW query exceeded byte budget: {hnsw_bytes} bytes"
    );
}
