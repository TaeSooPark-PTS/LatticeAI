use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use lattice_inferd::audio::{frame_samples, pcm_ring, AudioEpoch, Player};
use lattice_inferd::barge::{BargeConfig, BargeIn, EchoControl, Interrupter, Listener};
use lattice_inferd::vad::LevelDetector;

struct CountingAlloc;

static HEAP_CALLS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
}

fn count() {
    if COUNTING.try_with(Cell::get).unwrap_or(false) {
        HEAP_CALLS.fetch_add(1, Ordering::Relaxed);
    }
}

// SAFETY: Every method forwards to the System allocator with the caller's arguments unchanged, so System's GlobalAlloc guarantees carry over; the counter never allocates.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        count();
        System.dealloc(pointer, layout)
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn heap_calls(work: impl FnOnce()) -> usize {
    let before = HEAP_CALLS.load(Ordering::SeqCst);
    COUNTING.with(|active| active.set(true));
    work();
    COUNTING.with(|active| active.set(false));
    HEAP_CALLS.load(Ordering::SeqCst) - before
}

#[test]
fn neither_audio_callback_touches_the_heap() {
    let rate = 48_000;
    let (mut writer, reader) = pcm_ring(20, frame_samples(rate));
    let epoch = AudioEpoch::new();
    let mut player = Player::new(reader, epoch.clone(), rate);
    let barge = BargeIn::new(
        BargeConfig::default(),
        EchoControl::System,
        Interrupter::default(),
        || Ok(Box::new(LevelDetector::new(512, 40.0))),
    )
    .expect("barge");
    let (_listener, mut capture) = Listener::start(barge, |_| {}).expect("listener");
    let frame = vec![1_000_i16; frame_samples(rate)];
    let input = vec![9_000_i16; 160];
    let mut out = vec![0_i16; 512];
    assert!(heap_calls(|| drop(Vec::<u8>::with_capacity(1))) >= 2);
    for round in 0..500_u32 {
        while writer.push(epoch.current(), round, &frame).is_ok() {}
        let calls = heap_calls(|| {
            player.fill(&mut out);
            capture.accept(&input);
            if round % 50 == 0 {
                epoch.advance();
            }
            player.fill(&mut out);
        });
        assert_eq!(calls, 0, "round {round}");
    }
    assert!(player.meter().voided() > 0);
}
