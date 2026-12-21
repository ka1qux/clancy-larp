//! A few worker threads that share one queue of work, for preparation done
//! off the title's threads (textures read and detiled, mip textures made
//! ahead). One thread did each before; on a CPU with cores to spare a burst
//! of large textures waited behind one another there.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

/// The queue the workers take from, oldest first. Its lock is held only to
/// put or take one item, never over the work itself.
pub(crate) struct Workers<T> {
    items: Mutex<VecDeque<T>>,
    ready: Condvar,
    /// Items it holds at most (`None`: no bound).
    places: Option<usize>,
}

impl<T> Workers<T> {
    fn new(places: Option<usize>) -> Self {
        Workers { items: Mutex::new(VecDeque::new()), ready: Condvar::new(), places }
    }

    /// Queues `item` and wakes a worker that waits; false (the item dropped)
    /// when the queue has no place left. Never waits for a place.
    pub(crate) fn push(&self, item: T) -> bool {
        let mut items = self.items.lock().unwrap_or_else(|e| e.into_inner());
        if self.places.is_some_and(|places| items.len() >= places) {
            return false;
        }
        items.push_back(item);
        drop(items);
        self.ready.notify_one();
        true
    }

    /// The oldest item, waiting for one.
    fn pop(&self) -> T {
        let mut items = self.items.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(item) = items.pop_front() {
                return item;
            }
            items = self.ready.wait(items).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// How many workers a pool of at most `most` gets on `cpus` logical
/// processors: one per four of them, at least one (one below 8, two from
/// 8, three from 12, four from 16), so the title's own threads keep theirs.
pub(crate) fn count(cpus: usize, most: usize) -> usize {
    (cpus / 4).clamp(1, most.max(1))
}

/// Starts up to `most` workers (by [`count`] of the logical processors the
/// process may run on, its affinity: `clancy_core::processors::usable`, not
/// all the PC has) named `name`, each calling `start` once and then `work`
/// on each item it takes. `None` when not one could be started (the caller
/// does the work itself then); fewer started than asked are said and serve
/// the queue.
pub(crate) fn start<T: Send + 'static>(
    name: &str,
    most: usize,
    places: Option<usize>,
    start: fn(),
    work: impl Fn(T) + Send + Sync + 'static,
) -> Option<Arc<Workers<T>>> {
    let cpus = clancy_core::processors::usable();
    start_exactly(name, count(cpus, most), places, start, work).map(|(queue, _)| queue)
}

/// [`start`] with `wanted` workers, counted by the caller (none: `None`),
/// with how many started.
pub(crate) fn start_exactly<T: Send + 'static>(
    name: &str,
    wanted: usize,
    places: Option<usize>,
    start: fn(),
    work: impl Fn(T) + Send + Sync + 'static,
) -> Option<(Arc<Workers<T>>, usize)> {
    let queue = Arc::new(Workers::new(places));
    let work = Arc::new(work);
    let mut started = 0;
    for i in 0..wanted {
        let (queue, work) = (queue.clone(), work.clone());
        let thread_name = if wanted == 1 { name.to_owned() } else { format!("{name}-{i}") };
        let body = move || {
            start();
            loop {
                work(queue.pop());
            }
        };
        match std::thread::Builder::new().name(thread_name).spawn(body) {
            Ok(_) => started += 1,
            Err(e) => tracing::warn!("{name}: worker {i} of {wanted} could not be started: {e}"),
        }
    }
    (started > 0).then_some((queue, started))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_pool_has_one_worker_per_four_cpus_within_its_bound() {
        assert_eq!([1, 7, 8, 11, 12, 16, 64].map(|cpus| count(cpus, 4)), [1, 1, 2, 2, 3, 4, 4]);
        assert_eq!(count(64, 3), 3);
        assert_eq!(count(64, 0), 1);
    }

    #[test]
    fn a_bounded_queue_refuses_past_its_places_and_gives_the_oldest_first() {
        let q = Workers::new(Some(2));
        assert!(q.push(1) && q.push(2));
        assert!(!q.push(3));
        assert_eq!((q.pop(), q.pop()), (1, 2));
        assert!(q.push(4));
    }

    #[test]
    fn the_workers_do_every_item_once() {
        static DONE: AtomicUsize = AtomicUsize::new(0);
        static SUM: AtomicUsize = AtomicUsize::new(0);
        let q = start("clancy-workers-test", 4, None, || {}, |n: usize| {
            SUM.fetch_add(n, Ordering::SeqCst);
            DONE.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        for n in 1..=1000 {
            assert!(q.push(n));
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while DONE.load(Ordering::SeqCst) < 1000 && std::time::Instant::now() < until {
            std::thread::yield_now();
        }
        assert_eq!((DONE.load(Ordering::SeqCst), SUM.load(Ordering::SeqCst)), (1000, 500_500));
    }
}
