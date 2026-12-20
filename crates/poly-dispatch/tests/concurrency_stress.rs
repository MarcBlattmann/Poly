use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

use poly_dispatch::group::{Group, NotifyItem};
use poly_dispatch::once::{OnceState, run_once};
use poly_dispatch::queue::{Queue, QueueKind, WorkItem};
use poly_dispatch::semaphore::Semaphore;

#[test]
fn dispatch_once_concurrent_stress() {
    for _ in 0..64 {
        let pred = AtomicIsize::new(OnceState::NOT_STARTED);
        let init_count = AtomicUsize::new(0);
        let published = AtomicUsize::new(0);

        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    run_once(&pred, || {
                        init_count.fetch_add(1, Ordering::Relaxed);
                        published.store(0xDEAD_BEEF, Ordering::Relaxed);
                    });
                    assert_eq!(published.load(Ordering::Relaxed), 0xDEAD_BEEF);
                });
            }
        });
        assert_eq!(init_count.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn concurrent_queue_barrier_exclusion_stress() {
    let queue = Mutex::new(Queue::new(1, QueueKind::Concurrent, Some(b"stress"), 0, 0, None));
    let queue_ref = &queue;
    let active_normal = AtomicUsize::new(0);
    let active_barrier = AtomicUsize::new(0);
    let completed = AtomicUsize::new(0);

    const PRODUCERS: usize = 4;
    const ITEMS_PER_PRODUCER: usize = 120;
    const TOTAL: usize = PRODUCERS * ITEMS_PER_PRODUCER;

    std::thread::scope(|scope| {
        for p in 0..PRODUCERS {
            scope.spawn(move || {
                for i in 0..ITEMS_PER_PRODUCER {
                    let item =
                        WorkItem { func: 0x1000 + p, context: i, is_block: false, barrier: i % 11 == 0, group_id: 0 };
                    queue_ref.lock().unwrap().push_work(item);
                    if i % 7 == 0 {
                        std::thread::yield_now();
                    }
                }
            });
        }

        for _ in 0..4 {
            scope.spawn(|| {
                while completed.load(Ordering::Acquire) < TOTAL {
                    let item = { queue_ref.lock().unwrap().pop_next_runnable() };
                    let Some(item) = item else {
                        std::thread::yield_now();
                        continue;
                    };
                    if item.barrier {
                        let prev_b = active_barrier.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(prev_b, 0, "two barriers ran concurrently");
                        assert_eq!(
                            active_normal.load(Ordering::SeqCst),
                            0,
                            "normal item ran concurrently with barrier"
                        );
                        std::thread::yield_now();
                        active_barrier.fetch_sub(1, Ordering::SeqCst);
                    } else {
                        active_normal.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(
                            active_barrier.load(Ordering::SeqCst),
                            0,
                            "barrier ran concurrently with normal item"
                        );
                        std::thread::yield_now();
                        active_normal.fetch_sub(1, Ordering::SeqCst);
                    }
                    queue_ref.lock().unwrap().finish_work(item.barrier);
                    completed.fetch_add(1, Ordering::Release);
                }
            });
        }
    });

    let q = queue.lock().unwrap();
    assert_eq!(completed.load(Ordering::SeqCst), TOTAL);
    assert_eq!(q.active_count, 0);
    assert!(!q.barrier_active);
    assert!(q.pending.is_empty());
}

#[test]
fn semaphore_and_group_concurrent_stress() {
    let sem_state = (Mutex::new(Semaphore::new(2).unwrap()), Condvar::new());
    let group = Mutex::new(Group::new());
    let permits_held = AtomicUsize::new(0);
    let max_held = AtomicUsize::new(0);
    let notify_fired = AtomicUsize::new(0);

    const WORKERS: usize = 6;
    const ROUNDS: usize = 80;

    {
        let mut g = group.lock().unwrap();
        for _ in 0..WORKERS {
            g.enter();
        }
        let immediate = g.add_notify(NotifyItem { queue_id: 1, work_fn: 1, ctx: 1, is_block: false });
        assert!(immediate.is_none());
    }

    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                for _ in 0..ROUNDS {
                    {
                        let mut s = sem_state.0.lock().unwrap();
                        while !s.try_acquire() {
                            s.add_waiter();
                            s = sem_state.1.wait(s).unwrap();
                            s.remove_waiter();
                        }
                    }
                    let cur = permits_held.fetch_add(1, Ordering::SeqCst) + 1;
                    max_held.fetch_max(cur, Ordering::SeqCst);
                    assert!(cur <= 2, "semaphore permitted more than 2 concurrent holders");
                    std::thread::yield_now();
                    permits_held.fetch_sub(1, Ordering::SeqCst);
                    {
                        let mut s = sem_state.0.lock().unwrap();
                        if s.signal() {
                            sem_state.1.notify_one();
                        }
                    }
                }
                let drained = group.lock().unwrap().leave().unwrap();
                notify_fired.fetch_add(drained.len(), Ordering::SeqCst);
            });
        }
    });

    assert_eq!(permits_held.load(Ordering::SeqCst), 0);
    assert!(max_held.load(Ordering::SeqCst) <= 2);
    assert_eq!(notify_fired.load(Ordering::SeqCst), 1);
    let s = sem_state.0.lock().unwrap();
    assert_eq!(s.count(), 2);
    assert_eq!(s.waiters(), 0);
    assert!(group.lock().unwrap().is_empty());
}
