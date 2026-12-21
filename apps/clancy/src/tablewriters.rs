//! One thread at a time in the rewrite of each table, for the title's shared tables of views
//! (`crate::hooks` `global_table_bound`, `CLANCY_GLOBAL_TABLE_LOCKS`): the first bind of a global
//! block in a frame rewrites the block's table, and a thread that comes for that table meanwhile
//! waits until it is whole. One lock for every block's also held up the threads that came for
//! *other* tables, which the title itself lets be rewritten side by side.
//!
//! **Why it does not lock up.** A block's setter may bind another block, so a thread may ask for a
//! table while it writes one. With one lock such a thread asked for nothing; here it asks, and
//! three things keep that from standing for good:
//!
//! 1. The title's binds within binds have no circle: on one thread alone a block whose setter
//!    came back to it would find its byte still clear and never end. A thread waits only for a
//!    table that a table it writes leads to, so threads cannot wait in a circle for one another
//!    either.
//! 2. Were there one all the same, [`Writers::claim`] sees it before it waits
//!    ([`Claim::Around`]), under the lock every wait begins under: the last thread to come goes on
//!    without the table to itself, as the title does.
//! 3. A circle through a lock of the title's own (one thread holds it and asks for a table whose
//!    writer waits for it) cannot be seen from here. A thread that already writes a table
//!    therefore waits no longer than [`NESTED_WAIT`] ([`Claim::Around`] again).
//!
//! A thread that writes none waits as it did for the one lock: whoever it waits for now, it
//! waited for then.
//!
//! No other lock is taken, and no function of the title's called, with [`Writers`]' own lock held.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The longest a thread that writes a table waits for another one's: a rewrite takes
/// microseconds, so this is reached by a wait that would not end, or a writer long off the
/// processor.
pub(crate) const NESTED_WAIT: Duration = Duration::from_millis(50);

/// What [`Writers::claim`] found.
pub(crate) enum Claim<'a, const N: usize> {
    /// The caller writes the table, until this is dropped.
    Mine(Writing<'a, N>),
    /// The table is written: before the call or while it waited.
    Done,
    /// The caller writes it already, further out.
    Inside,
    /// Not waited for, or no longer: the wait might never have ended.
    Around,
}

/// The caller's hold of a table's rewrite ([`Claim::Mine`]).
pub(crate) struct Writing<'a, const N: usize> {
    writers: &'a Writers<N>,
    table: usize,
}

impl<const N: usize> Drop for Writing<'_, N> {
    fn drop(&mut self) {
        let waited = {
            let mut state = self.writers.state();
            state.writer[self.table] = 0;
            state.waits.iter().any(|w| w.1 == self.table)
        };
        if waited {
            self.writers.over[self.table].notify_all();
        }
    }
}

struct State<const N: usize> {
    /// The thread that writes each table ([`me`]; 0: none).
    writer: [u32; N],
    /// The threads that wait, each with the table it waits for.
    waits: Vec<(u32, usize)>,
}

impl<const N: usize> State<N> {
    /// Whether the writer of `table` waits, itself or through others, for a table `me` writes.
    fn leads_to(&self, table: usize, me: u32) -> bool {
        let mut writer = self.writer[table];
        // (Each step goes to another waiting thread; no circle is ever waited in, so it ends.
        // Bounded all the same.)
        for _ in 0..=self.waits.len() {
            if writer == me {
                return true;
            }
            let Some(&(_, next)) = self.waits.iter().find(|w| w.0 == writer) else { return false };
            writer = self.writer[next];
        }
        true
    }
}

/// Who writes each of `N` tables now.
pub(crate) struct Writers<const N: usize> {
    state: Mutex<State<N>>,
    /// By table: its rewrite is over.
    over: [Condvar; N],
}

impl<const N: usize> Writers<N> {
    pub(crate) const fn new() -> Self {
        Writers { state: Mutex::new(State { writer: [0; N], waits: Vec::new() }), over: [const { Condvar::new() }; N] }
    }

    fn state(&self) -> MutexGuard<'_, State<N>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The rewrite of `table` for thread `me` (not 0), or what became of it: waits for the
    /// thread that has it. `done`: whether the table is written (asked under this one's lock).
    /// `waiting` is called once, before the first wait.
    pub(crate) fn claim(&self, table: usize, me: u32, done: impl Fn() -> bool, waiting: impl FnOnce()) -> Claim<'_, N> {
        let mut waiting = Some(waiting);
        let mut until: Option<Instant> = None;
        let mut state = self.state();
        loop {
            let writer = state.writer[table];
            if writer == me {
                return Claim::Inside;
            }
            if done() {
                return Claim::Done;
            }
            if writer == 0 {
                state.writer[table] = me;
                return Claim::Mine(Writing { writers: self, table });
            }
            if state.leads_to(table, me) {
                return Claim::Around;
            }
            if let Some(waiting) = waiting.take() {
                waiting();
                if state.writer.contains(&me) {
                    until = Some(Instant::now() + NESTED_WAIT);
                }
            }
            let left = until.map(|t| t.saturating_duration_since(Instant::now()));
            if left.is_some_and(|l| l.is_zero()) {
                return Claim::Around;
            }
            state.waits.push((me, table));
            state = match left {
                Some(left) => self.over[table].wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0,
                None => self.over[table].wait(state).unwrap_or_else(|e| e.into_inner()),
            };
            state.waits.retain(|w| w.0 != me);
        }
    }
}

/// The calling thread's number, which no other has: not 0.
pub(crate) fn me() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    thread_local!(static ME: u32 = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    ME.with(|me| *me)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
    use std::sync::{Arc, Barrier, mpsc};

    /// Runs `test` on a thread of its own and fails if it has not ended in time: a lock-up is a
    /// failure, not a test that hangs.
    fn within(seconds: u64, test: impl FnOnce() + Send + 'static) {
        let (tell, told) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            test();
            let _ = tell.send(());
        });
        match told.recv_timeout(Duration::from_secs(seconds)) {
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("not over in {seconds} s: locked up"),
            _ => thread.join().unwrap(),
        }
    }

    struct Random(u64);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    const TABLES: usize = 62;

    /// The title's side: a byte a block, a table of two halves a block (whole when they are the
    /// frame's number), and each block's setter binding others.
    struct Title {
        written: [AtomicBool; TABLES],
        halves: [[AtomicU64; 2]; TABLES],
        binds: Vec<Vec<usize>>,
        rewrites: [AtomicU32; TABLES],
        around: AtomicU32,
        torn: AtomicU32,
        writers: Writers<TABLES>,
    }

    impl Title {
        fn new(binds: Vec<Vec<usize>>) -> Title {
            Title {
                written: [const { AtomicBool::new(false) }; TABLES],
                halves: [const { [const { AtomicU64::new(0) }; 2] }; TABLES],
                binds,
                rewrites: [const { AtomicU32::new(0) }; TABLES],
                around: AtomicU32::new(0),
                torn: AtomicU32::new(0),
                writers: Writers::new(),
            }
        }

        /// The title's function: rewrites the table if the byte is clear.
        fn original(&self, block: usize, frame: u64) {
            if !self.written[block].load(SeqCst) {
                self.halves[block][0].store(0, SeqCst);
                for &other in &self.binds[block] {
                    self.bind(other, frame);
                }
                std::hint::spin_loop();
                self.halves[block][1].store(frame, SeqCst);
                self.halves[block][0].store(frame, SeqCst);
                self.rewrites[block].fetch_add(1, SeqCst);
                self.written[block].store(true, SeqCst);
            }
        }

        /// The hook, as `global_table_bound` is.
        fn bind(&self, block: usize, frame: u64) {
            let written = || self.written[block].load(SeqCst);
            if !written() {
                let claim = self.writers.claim(block, me(), written, || {});
                if matches!(claim, Claim::Around) {
                    self.around.fetch_add(1, SeqCst);
                }
                self.original(block, frame);
                drop(claim);
            } else {
                self.original(block, frame);
            }
            // What a draw recorded now reads.
            if self.halves[block].iter().any(|h| h.load(SeqCst) != frame) {
                self.torn.fetch_add(1, SeqCst);
            }
        }
    }

    /// Ten threads, 300 frames, every block's bind in another order on each; setters that bind up
    /// to three later blocks (a chain of up to 62).
    #[test]
    fn threads_never_lock_up_nor_read_a_table_half_written() {
        within(120, || {
            let mut random = Random(0x1234_5678_9abc_def1);
            let binds = (0..TABLES)
                .map(|b| (0..random.below(4)).filter(|_| b + 1 < TABLES).map(|_| b + 1 + random.below(TABLES - b - 1)).collect())
                .collect();
            let title = Arc::new(Title::new(binds));
            const THREADS: usize = 10;
            let (start, end) = (Arc::new(Barrier::new(THREADS + 1)), Arc::new(Barrier::new(THREADS + 1)));
            const FRAMES: u64 = 300;
            let threads: Vec<_> = (0..THREADS)
                .map(|t| {
                    let (title, start, end) = (title.clone(), start.clone(), end.clone());
                    std::thread::spawn(move || {
                        let mut random = Random(0x9e37_79b9 + t as u64 * 77);
                        for frame in 1..=FRAMES {
                            start.wait();
                            for _ in 0..200 {
                                title.bind(random.below(TABLES), frame);
                            }
                            for b in 0..TABLES {
                                title.bind((b * 7 + t * 11) % TABLES, frame);
                            }
                            end.wait();
                        }
                    })
                })
                .collect();
            for _ in 1..=FRAMES {
                title.written.iter().for_each(|w| w.store(false, SeqCst));
                start.wait();
                end.wait();
            }
            threads.into_iter().for_each(|t| t.join().unwrap());
            assert_eq!(title.torn.load(SeqCst), 0, "a table was read half written");
            assert_eq!(title.around.load(SeqCst), 0, "a wait was given up with no circle there");
            for (b, n) in title.rewrites.iter().enumerate() {
                assert_eq!(n.load(SeqCst), FRAMES as u32, "block {b} is rewritten once a frame");
            }
            let state = title.writers.state();
            assert!(state.waits.is_empty() && state.writer == [0; TABLES]);
        });
    }

    #[test]
    fn two_tables_are_written_side_by_side() {
        within(30, || {
            let writers: Writers<4> = Writers::new();
            let first = writers.claim(0, 1, || false, || panic!("waited"));
            let second = writers.claim(1, 2, || false, || panic!("waited"));
            assert!(matches!((&first, &second), (Claim::Mine(_), Claim::Mine(_))));
            assert!(matches!(writers.claim(0, 1, || false, || panic!("waited")), Claim::Inside));
            assert!(matches!(writers.claim(3, 1, || true, || panic!("waited")), Claim::Done));
            drop(first);
            assert!(matches!(writers.claim(0, 2, || false, || panic!("waited")), Claim::Mine(_)));
        });
    }

    #[test]
    fn a_thread_waits_for_the_table_another_writes_and_finds_it_written() {
        within(30, || {
            let writers: Arc<Writers<2>> = Arc::new(Writers::new());
            let written = Arc::new(AtomicBool::new(false));
            let Claim::Mine(mine) = writers.claim(0, 1, || false, || {}) else { panic!("free") };
            let waiter = {
                let (writers, written) = (writers.clone(), written.clone());
                std::thread::spawn(move || matches!(writers.claim(0, 2, || written.load(SeqCst), || {}), Claim::Done))
            };
            while writers.state().waits.is_empty() {
                std::thread::yield_now();
            }
            // Longer than a nested wait: one that writes nothing waits as long as it takes.
            std::thread::sleep(NESTED_WAIT * 2);
            assert!(!waiter.is_finished());
            written.store(true, SeqCst);
            drop(mine);
            assert!(waiter.join().unwrap());
        });
    }

    /// Circles of two and of three threads, each writing a table and asking for the next one's:
    /// the last to ask goes on at once, and the others then get theirs.
    #[test]
    fn a_circle_of_threads_is_seen_before_it_is_waited_in() {
        for length in [2usize, 3] {
            within(30, move || {
                let writers: Arc<Writers<3>> = Arc::new(Writers::new());
                let held = Arc::new(Barrier::new(length));
                let threads: Vec<_> = (0..length)
                    .map(|k| {
                        let (writers, held) = (writers.clone(), held.clone());
                        std::thread::spawn(move || {
                            let Claim::Mine(mine) = writers.claim(k, k as u32 + 1, || false, || {}) else { panic!("free") };
                            held.wait();
                            let next = writers.claim((k + 1) % length, k as u32 + 1, || false, || {});
                            let around = matches!(next, Claim::Around);
                            drop(next);
                            drop(mine);
                            around
                        })
                    })
                    .collect();
                let around = threads.into_iter().map(|t| t.join().unwrap()).filter(|&a| a).count();
                assert!(around >= 1, "nobody saw the circle of {length}");
                assert_eq!(writers.state().writer, [0; 3]);
            });
        }
    }

    /// A circle through a lock of the title's: one thread writes a table with it held and binds
    /// the table of another, whose setter waits for that lock.
    #[test]
    fn a_circle_through_a_lock_of_the_titles_ends() {
        within(30, || {
            let writers: Arc<Writers<2>> = Arc::new(Writers::new());
            let titles = Arc::new(Mutex::new(()));
            let both = Arc::new(Barrier::new(2));
            let other = {
                let (writers, titles, both) = (writers.clone(), titles.clone(), both.clone());
                std::thread::spawn(move || {
                    let mine = writers.claim(1, 2, || false, || {});
                    both.wait();
                    both.wait();
                    drop(titles.lock().unwrap());
                    drop(mine);
                })
            };
            let mine = writers.claim(0, 1, || false, || {});
            both.wait();
            let lock = titles.lock().unwrap();
            both.wait();
            let nested = writers.claim(1, 1, || false, || {});
            assert!(matches!(nested, Claim::Around));
            drop(nested);
            drop(lock);
            drop(mine);
            other.join().unwrap();
        });
    }
}
