use std::sync::atomic::AtomicUsize;
use std::task::Wake;

use super::*;

#[derive(Default)]
struct CountingWaker {
    woken: AtomicUsize,
}

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.woken.fetch_add(1, Ordering::SeqCst);
    }
}

fn poll_once<F: Future + Unpin>(future: &mut F, waker: &Arc<CountingWaker>) -> Poll<F::Output> {
    let waker = Waker::from(Arc::clone(waker));
    let mut cx = Context::from_waker(&waker);
    Pin::new(future).poll(&mut cx)
}

#[test]
fn cancelling_wakes_a_waiter_once_and_it_resolves() {
    let handle = CancelHandle::new();
    let waker = Arc::new(CountingWaker::default());
    let mut waiting = handle.cancelled();
    assert!(poll_once(&mut waiting, &waker).is_pending());
    assert!(poll_once(&mut waiting, &waker).is_pending());
    assert_eq!(
        handle.waiting(),
        1,
        "a re-poll with the same waker must not register twice"
    );
    handle.cancel();
    assert_eq!(waker.woken.load(Ordering::SeqCst), 1);
    assert_eq!(handle.waiting(), 0);
    assert!(poll_once(&mut waiting, &waker).is_ready());
}

#[test]
fn a_parent_cancel_wakes_a_waiter_on_a_grandchild() {
    let root = CancelHandle::new();
    let grandchild = root.child().child();
    let waker = Arc::new(CountingWaker::default());
    let mut waiting = grandchild.cancelled();
    assert!(poll_once(&mut waiting, &waker).is_pending());
    assert_eq!(root.waiting(), 1);
    root.cancel();
    assert_eq!(waker.woken.load(Ordering::SeqCst), 1);
    assert!(grandchild.is_cancelled());
    assert!(poll_once(&mut waiting, &waker).is_ready());
}

#[test]
fn cancelling_a_child_leaves_the_parent_running() {
    let root = CancelHandle::new();
    let child = root.child();
    child.cancel();
    assert!(child.is_cancelled());
    assert!(!root.is_cancelled());
}

#[test]
fn dropping_a_waiter_unregisters_it_everywhere_but_keeps_its_neighbour() {
    let root = CancelHandle::new();
    let child = root.child();
    let waker = Arc::new(CountingWaker::default());
    let mut first = child.cancelled();
    let mut second = child.cancelled();
    assert!(poll_once(&mut first, &waker).is_pending());
    assert!(poll_once(&mut second, &waker).is_pending());
    assert_eq!(root.waiting(), 2);
    drop(first);
    assert_eq!(root.waiting(), 1);
    assert_eq!(child.waiting(), 1);
    root.cancel();
    assert_eq!(waker.woken.load(Ordering::SeqCst), 1);
    assert!(poll_once(&mut second, &waker).is_ready());
}

#[test]
fn an_already_cancelled_handle_resolves_without_registering() {
    let handle = CancelHandle::new();
    handle.cancel();
    let waker = Arc::new(CountingWaker::default());
    let mut waiting = handle.cancelled();
    assert!(poll_once(&mut waiting, &waker).is_ready());
    assert_eq!(handle.waiting(), 0);
}

#[test]
fn a_scoped_future_finishes_with_its_value_or_stops_on_cancel() {
    let handle = CancelHandle::new();
    let waker = Arc::new(CountingWaker::default());
    let mut done = handle.scoped(std::future::ready(7));
    assert!(matches!(poll_once(&mut done, &waker), Poll::Ready(Ok(7))));
    assert_eq!(
        handle.waiting(),
        0,
        "a finished scope must not stay registered"
    );

    let mut stuck = handle.scoped(std::future::pending::<u8>());
    assert!(poll_once(&mut stuck, &waker).is_pending());
    handle.cancel();
    assert_eq!(waker.woken.load(Ordering::SeqCst), 1);
    match poll_once(&mut stuck, &waker) {
        Poll::Ready(Err(HarnessError::Cancelled { reason })) => {
            assert_eq!(reason, "execution context cancelled")
        }
        _ => panic!("a cancelled scope must resolve to Cancelled"),
    }
}
