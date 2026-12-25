use std::cell::RefCell;
use std::sync::{Arc, Condvar, Mutex};

type Job<R> = Box<dyn FnOnce() -> R + Send>;

#[derive(Default)]
struct Table {
    waiting: Vec<bool>,
    done: Vec<bool>,
    turn: Option<usize>,
}

#[derive(Default)]
struct Turns {
    table: Mutex<Table>,
    changed: Condvar,
}

thread_local! {
    static SEAT: RefCell<Option<(Arc<Turns>, usize)>> = const { RefCell::new(None) };
}

pub(super) fn wait() {
    let Some((turns, seat)) = SEAT.with(|current| current.borrow().clone()) else {
        return;
    };
    let mut table = turns.table.lock().unwrap();
    table.waiting[seat] = true;
    turns.changed.notify_all();
    while table.turn != Some(seat) {
        table = turns.changed.wait(table).unwrap();
    }
    table.turn = None;
    table.waiting[seat] = false;
}

fn play<R: Send + 'static>(jobs: Vec<Job<R>>, plan: &mut Vec<(usize, usize)>) -> Vec<R> {
    let turns = Arc::new(Turns::default());
    {
        let mut table = turns.table.lock().unwrap();
        table.waiting = vec![false; jobs.len()];
        table.done = vec![false; jobs.len()];
    }
    let threads: Vec<_> = jobs
        .into_iter()
        .enumerate()
        .map(|(seat, job)| {
            let turns = turns.clone();
            std::thread::spawn(move || {
                SEAT.with(|current| *current.borrow_mut() = Some((turns.clone(), seat)));
                let result = job();
                turns.table.lock().unwrap().done[seat] = true;
                turns.changed.notify_all();
                result
            })
        })
        .collect();
    let mut depth = 0;
    let mut table = turns.table.lock().unwrap();
    loop {
        let settled = |table: &Table| {
            table.turn.is_none()
                && (0..table.done.len()).all(|seat| table.done[seat] || table.waiting[seat])
        };
        while !settled(&table) {
            table = turns.changed.wait(table).unwrap();
        }
        let ready: Vec<usize> = (0..table.done.len()).filter(|s| !table.done[*s]).collect();
        if ready.is_empty() {
            break;
        }
        if depth == plan.len() {
            plan.push((0, ready.len()));
        }
        table.turn = Some(ready[plan[depth].0]);
        depth += 1;
        turns.changed.notify_all();
    }
    drop(table);
    threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect()
}

pub(super) fn every_order<R: Send + 'static>(
    mut setup: impl FnMut() -> Vec<Job<R>>,
    mut check: impl FnMut(Vec<R>, &str),
) -> usize {
    let mut plan: Vec<(usize, usize)> = Vec::new();
    let mut orders = 0;
    loop {
        let results = play(setup(), &mut plan);
        orders += 1;
        let order: Vec<String> = plan.iter().map(|(pick, _)| pick.to_string()).collect();
        check(results, &order.join(""));
        while plan.last().is_some_and(|(pick, of)| pick + 1 == *of) {
            plan.pop();
        }
        match plan.last_mut() {
            Some((pick, _)) => *pick += 1,
            None => return orders,
        }
    }
}
