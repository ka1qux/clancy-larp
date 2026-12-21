//! Who rewrites the title's shared tables of views (`crate::hooks` `global_table_bound`,
//! `CLANCY_GLOBAL_TABLE_LOCKS`). The first bind of a global block in a frame rewrites the block's
//! table, and a thread that comes for that table meanwhile waits until it is whole: an entry is
//! first written as the null view, and a draw recorded then would show it for a frame. One lock
//! for every block's table also holds up the threads that come for *other* tables, which the
//! title itself lets be rewritten side by side.
//!
//! A block's setter may bind another block, so a thread may come for a table while it writes one.
//! Were every table to have a lock of its own, that thread would wait with one held, for a writer
//! that may itself be waiting for it. So there are two ways to write a table, in one structure:
//!
//! - **alone**, as with the one lock: it begins when nobody writes any table, nobody else begins
//!   meanwhile, and the binds its setter makes go straight through;
//! - **apart**: it begins when nobody writes alone and nobody writes this table; others write
//!   theirs beside it.
//!
//! Every table begins alone. One rewritten [`PROVEN`] times whose setter was never seen to bind
//! another block ([`Writers::nests`], told also of the binds that found their table written) is
//! written apart from then on; one whose setter was seen to, once, is written alone for good.
//!
//! **No table is given half written, and nothing locks up that did not before.** A thread that
//! waits writes no table, but for one case: a setter that binds another block for the first time
//! after [`PROVEN`] rewrites without, while another thread writes that very table. It waits as
//! long as that takes, a writer off the processor included. Its wait does not end only if the
//! writer waits for something it holds: a circle of blocks, which the title cannot have (one
//! thread alone would never come out of it), or a lock of the title's own taken by both setters.
//! For that, after [`STUCK`], long past any pause and well before the watchdog ends the run, it
//! goes on ([`Claim::Stuck`]; said in the log) and every table is written alone until the title
//! ends.
//!
//! No function of the title's is called, and no other lock taken, with [`Writers`]' own lock held.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The rewrites of a table with no other block bound after which it is written apart.
const PROVEN: u8 = 64;

/// The time after which a wait with a table held is one that does not end.
pub(crate) const STUCK: Duration = Duration::from_secs(10);

/// What [`Writers::claim`] found.
pub(crate) enum Claim<'a, const N: usize> {
    /// The caller writes the table, until this is dropped.
    Mine(Writing<'a, N>),
    /// The table is written: before the call or while it waited.
    Done,
    /// The caller writes it within the table it writes alone.
    Within,
    /// The wait does not end ([`STUCK`]).
    Stuck,
}

/// The caller's hold of a table's rewrite ([`Claim::Mine`]).
pub(crate) struct Writing<'a, const N: usize> {
    writers: &'a Writers<N>,
    table: usize,
    alone: bool,
}

impl<const N: usize> Writing<'_, N> {
    /// Whether others may write other tables meanwhile.
    pub(crate) fn apart(&self) -> bool {
        !self.alone
    }
}

impl<const N: usize> Drop for Writing<'_, N> {
    fn drop(&mut self) {
        let waited = {
            let mut state = self.writers.state();
            if self.alone {
                state.alone = 0;
                if !self.writers.nests[self.table].load(Relaxed) {
                    let clean = &mut state.clean[self.table];
                    *clean = clean.saturating_add(1).min(PROVEN);
                }
            } else {
                state.writer[self.table] = 0;
                state.apart -= 1;
            }
            state.waiting > 0
        };
        // (Whichever they wait for: a handful of threads, some tens of times a frame.)
        if waited {
            self.writers.over.notify_all();
        }
    }
}

struct State<const N: usize> {
    /// The thread that writes alone ([`me`]; 0: none).
    alone: u32,
    /// The thread that writes each table apart (0: none), and how many are written so.
    writer: [u32; N],
    apart: u32,
    /// Rewrites alone in which no other block was bound, up to [`PROVEN`].
    clean: [u8; N],
    waiting: u32,
    /// A wait did not end: every table is written alone.
    stuck: bool,
}

/// Who writes each of `N` tables now.
pub(crate) struct Writers<const N: usize> {
    state: Mutex<State<N>>,
    /// Somebody's rewrite is over.
    over: Condvar,
    /// The tables whose setter was seen to bind another block.
    nests: [AtomicBool; N],
    stuck_after: Duration,
}

impl<const N: usize> Writers<N> {
    pub(crate) const fn new(stuck_after: Duration) -> Self {
        Writers {
            state: Mutex::new(State { alone: 0, writer: [0; N], apart: 0, clean: [0; N], waiting: 0, stuck: false }),
            over: Condvar::new(),
            nests: [const { AtomicBool::new(false) }; N],
            stuck_after,
        }
    }

    fn state(&self) -> MutexGuard<'_, State<N>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The setter of `table` binds another block, whether that one's table is written or not.
    /// True the first time.
    pub(crate) fn nests(&self, table: usize) -> bool {
        !self.nests[table].load(Relaxed) && !self.nests[table].swap(true, Relaxed)
    }

    /// The rewrite of `table` for thread `me` (not 0), or what became of it: waits for the
    /// threads in its way. `side_by_side`: tables may be written apart now (false: each alone, as
    /// with one lock). `done`: whether the table is written (asked under this one's lock).
    /// `waiting` is called once, before the first wait.
    pub(crate) fn claim(
        &self,
        table: usize,
        me: u32,
        side_by_side: bool,
        done: impl Fn() -> bool,
        waiting: impl FnOnce(),
    ) -> Claim<'_, N> {
        let mut waiting = Some(waiting);
        let mut until: Option<Instant> = None;
        let mut state = self.state();
        loop {
            // Its own: within the one it writes alone, or (which the title does not do) again.
            if state.alone == me || state.writer[table] == me {
                return Claim::Within;
            }
            if done() {
                return Claim::Done;
            }
            // It writes a table apart, whose setter binds this block: the first time it does.
            let holds = state.apart > 0 && state.writer.contains(&me);
            let proven = state.clean[table] == PROVEN && !self.nests[table].load(Relaxed);
            let apart = holds || (side_by_side && proven && !state.stuck);
            let free = if apart { state.writer[table] == 0 } else { state.apart == 0 };
            if free && state.alone == 0 {
                if apart {
                    state.writer[table] = me;
                    state.apart += 1;
                } else {
                    state.alone = me;
                }
                return Claim::Mine(Writing { writers: self, table, alone: !apart });
            }
            if let Some(waiting) = waiting.take() {
                waiting();
                until = holds.then(|| Instant::now() + self.stuck_after);
            }
            let left = until.map(|t| t.saturating_duration_since(Instant::now()));
            if left.is_some_and(|l| l.is_zero()) {
                state.stuck = true;
                return Claim::Stuck;
            }
            state.waiting += 1;
            state = match left {
                Some(left) => self.over.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0,
                None => self.over.wait(state).unwrap_or_else(|e| e.into_inner()),
            };
            state.waiting -= 1;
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
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst};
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
    const ENTRIES: usize = 40;

    thread_local! {
        /// The block whose setter the thread is in, and one more (0: none).
        static INSIDE: Cell<usize> = const { Cell::new(0) };
    }

    /// The title's side: a byte a block, a table of entries a block (null: 0, else the frame's
    /// view), each block's setter binding others, and a writer taken off the processor.
    struct Title {
        written: [AtomicBool; TABLES],
        entries: Vec<[AtomicU64; ENTRIES]>,
        /// By block: those its setter binds, each in the frames that divide by its number.
        binds: Vec<Vec<(usize, u64)>>,
        /// The block whose writer stops in the middle, for how long.
        stops: Option<(usize, Duration)>,
        rewrites: [AtomicU32; TABLES],
        null_read: AtomicU32,
        stuck: AtomicU32,
        apart: AtomicU32,
        side_by_side: AtomicBool,
        writers: Writers<TABLES>,
    }

    impl Title {
        fn new(binds: Vec<Vec<(usize, u64)>>) -> Title {
            Title {
                written: [const { AtomicBool::new(false) }; TABLES],
                entries: (0..TABLES).map(|_| [const { AtomicU64::new(0) }; ENTRIES]).collect(),
                binds,
                stops: None,
                rewrites: [const { AtomicU32::new(0) }; TABLES],
                null_read: AtomicU32::new(0),
                stuck: AtomicU32::new(0),
                apart: AtomicU32::new(0),
                side_by_side: AtomicBool::new(true),
                writers: Writers::new(Duration::from_secs(60)),
            }
        }

        fn next_frame(&self) {
            self.written.iter().for_each(|w| w.store(false, SeqCst));
        }

        /// The title's function: rewrites the table if the byte is clear.
        fn original(&self, block: usize, frame: u64) {
            if self.written[block].load(SeqCst) {
                return;
            }
            for (i, entry) in self.entries[block].iter().enumerate() {
                entry.store(0, SeqCst);
                if i == ENTRIES / 2 {
                    for &(other, every) in &self.binds[block] {
                        if frame.is_multiple_of(every) {
                            self.bind(other, frame);
                        }
                    }
                    if let Some((_, long)) = self.stops.filter(|s| s.0 == block) {
                        std::thread::sleep(long);
                    }
                }
                entry.store(frame, SeqCst);
            }
            self.rewrites[block].fetch_add(1, SeqCst);
            self.written[block].store(true, SeqCst);
        }

        /// The hook, as `global_table_bound` is.
        fn bind(&self, block: usize, frame: u64) {
            let written = || self.written[block].load(SeqCst);
            let outer = INSIDE.get();
            if outer != 0 {
                self.writers.nests(outer - 1);
            }
            if written() {
                self.original(block, frame);
            } else {
                let claim = self.writers.claim(block, me(), self.side_by_side.load(SeqCst), written, || {});
                match &claim {
                    Claim::Stuck => {
                        self.stuck.fetch_add(1, SeqCst);
                    }
                    Claim::Mine(writing) if writing.apart() => {
                        self.apart.fetch_add(1, SeqCst);
                    }
                    _ => {}
                }
                INSIDE.set(block + 1);
                self.original(block, frame);
                INSIDE.set(outer);
                drop(claim);
            }
            // What a draw recorded now reads.
            if self.entries[block].iter().any(|e| e.load(SeqCst) != frame) {
                self.null_read.fetch_add(1, SeqCst);
            }
        }
    }

    /// A writer off the processor for 80 ms in the middle of a table, while another thread's
    /// setter binds that block, and draws that read it: in no frame is a view read that is not
    /// there, neither where the setter always binds it nor where it first does once its block is
    /// written apart.
    #[test]
    fn a_stopped_writer_and_a_bind_within_a_bind_show_no_null_view() {
        const STOPPED: usize = 5;
        const BINDS_IT: usize = 3;
        for first in [1u64, 100] {
            within(120, move || {
                let mut binds = vec![Vec::new(); TABLES];
                binds[BINDS_IT].push((STOPPED, first));
                let mut title = Title::new(binds);
                // Both written so often that they are apart where they may be.
                let learnt = if first == 1 { 0 } else { 99 };
                for frame in 1..=learnt {
                    title.next_frame();
                    title.bind(BINDS_IT, frame);
                    title.bind(STOPPED, frame);
                }
                assert_eq!(title.apart.load(SeqCst) > 0, first != 1);
                title.stops = Some((STOPPED, Duration::from_millis(80)));
                let title = Arc::new(title);
                let (start, end) = (Arc::new(Barrier::new(4)), Arc::new(Barrier::new(4)));
                const FRAMES: u64 = 20;
                // One writes the table and stops in it, one comes for it within its own, and one
                // draws with it; all draw with it for a while after.
                let threads: Vec<_> = [(STOPPED, 0u64), (BINDS_IT, 20), (STOPPED, 40)]
                    .into_iter()
                    .map(|(block, after)| {
                        let (title, start, end) = (title.clone(), start.clone(), end.clone());
                        std::thread::spawn(move || {
                            for k in 1..=FRAMES {
                                start.wait();
                                std::thread::sleep(Duration::from_millis(after));
                                title.bind(block, 100 * k);
                                let until = Instant::now() + Duration::from_millis(60);
                                while Instant::now() < until {
                                    title.bind(STOPPED, 100 * k);
                                }
                                end.wait();
                            }
                        })
                    })
                    .collect();
                for _ in 0..FRAMES {
                    title.next_frame();
                    start.wait();
                    end.wait();
                }
                threads.into_iter().for_each(|t| t.join().unwrap());
                assert_eq!(title.null_read.load(SeqCst), 0, "a null view was read (first bind within: {first})");
                assert_eq!(title.stuck.load(SeqCst), 0);
                assert!(title.writers.nests[BINDS_IT].load(SeqCst) && !title.writers.nests[STOPPED].load(SeqCst));
                assert_eq!(u64::from(title.rewrites[STOPPED].load(SeqCst)), learnt + FRAMES);
            });
        }
    }

    /// Ten threads, 500 frames, every block's bind in another order on each; setters that bind up
    /// to three later blocks (a chain of them), some only in some frames; and side by side on and
    /// off again in the middle of frames.
    #[test]
    fn threads_never_lock_up_nor_read_a_table_half_written() {
        within(240, || {
            let mut random = Random(0x1234_5678_9abc_def1);
            // Some half of the blocks bind none: those that may be written apart.
            let mut binds = vec![Vec::new(); TABLES];
            for (b, binds) in binds.iter_mut().enumerate().take(TABLES - 1) {
                for _ in 0..random.below(8).saturating_sub(4) {
                    binds.push((b + 1 + random.below(TABLES - b - 1), [1u64, 1, 7, 150][random.below(4)]));
                }
            }
            let title = Arc::new(Title::new(binds));
            const THREADS: usize = 10;
            let (start, end) = (Arc::new(Barrier::new(THREADS + 1)), Arc::new(Barrier::new(THREADS + 1)));
            const FRAMES: u64 = 500;
            let threads: Vec<_> = (0..THREADS)
                .map(|t| {
                    let (title, start, end) = (title.clone(), start.clone(), end.clone());
                    std::thread::spawn(move || {
                        let mut random = Random(0x9e37_79b9 + t as u64 * 77);
                        for frame in 1..=FRAMES {
                            start.wait();
                            for k in 0..150 {
                                title.bind(random.below(TABLES), frame);
                                if t == 0 && k % 50 == 0 && frame > 200 {
                                    title.side_by_side.fetch_xor(true, SeqCst);
                                }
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
                title.next_frame();
                start.wait();
                end.wait();
            }
            threads.into_iter().for_each(|t| t.join().unwrap());
            assert_eq!(title.null_read.load(SeqCst), 0, "a table was read half written");
            assert_eq!(title.stuck.load(SeqCst), 0, "a wait was given up with no circle there");
            for (b, n) in title.rewrites.iter().enumerate() {
                assert_eq!(n.load(SeqCst), FRAMES as u32, "block {b} is rewritten once a frame");
            }
            assert!(title.apart.load(SeqCst) > 1_000, "tables were written apart");
            for (b, binds) in title.binds.iter().enumerate() {
                assert_eq!(title.writers.nests[b].load(SeqCst), !binds.is_empty(), "block {b}");
            }
            let state = title.writers.state();
            assert!(state.alone == 0 && state.apart == 0 && state.waiting == 0 && state.writer == [0; TABLES]);
        });
    }

    /// Writes `table` often enough that it is written apart.
    fn prove<const N: usize>(writers: &Writers<N>, table: usize) {
        for _ in 0..PROVEN {
            assert!(matches!(writers.claim(table, 9, true, || false, || panic!("waited")), Claim::Mine(w) if !w.apart()));
        }
    }

    #[test]
    fn only_proven_tables_are_written_side_by_side() {
        within(30, || {
            let writers: Writers<4> = Writers::new(STUCK);
            prove(&writers, 0);
            prove(&writers, 1);
            {
                let first = writers.claim(0, 1, true, || false, || panic!("waited"));
                let second = writers.claim(1, 2, true, || false, || panic!("waited"));
                assert!(matches!(&first, Claim::Mine(w) if w.apart()));
                assert!(matches!(&second, Claim::Mine(w) if w.apart()));
                assert!(matches!(writers.claim(3, 3, true, || true, || panic!("waited")), Claim::Done));
            }
            // Not where they are not asked for, nor once its setter has bound another.
            assert!(matches!(writers.claim(0, 1, false, || false, || panic!("waited")), Claim::Mine(w) if !w.apart()));
            assert!(writers.nests(0) && !writers.nests(0));
            assert!(matches!(writers.claim(0, 1, true, || false, || panic!("waited")), Claim::Mine(w) if !w.apart()));
            // Within a table written alone every bind goes through.
            let _alone = writers.claim(2, 1, true, || false, || panic!("waited"));
            assert!(matches!(writers.claim(1, 1, true, || false, || panic!("waited")), Claim::Within));
        });
    }

    /// One that writes nothing waits as long as it takes, both ways round: for a table written
    /// alone while it comes for one written apart, and the reverse.
    #[test]
    fn alone_and_apart_keep_each_other_out() {
        for alone_first in [true, false] {
            within(30, move || {
                let writers: Arc<Writers<2>> = Arc::new(Writers::new(Duration::from_millis(20)));
                prove(&writers, 0);
                let (first, second) = if alone_first { (1, 0) } else { (0, 1) };
                let mine = writers.claim(first, 1, true, || false, || panic!("waited"));
                let waiter = {
                    let writers = writers.clone();
                    std::thread::spawn(move || {
                        let claim = writers.claim(second, 2, true, || false, || {});
                        matches!(claim, Claim::Mine(w) if w.apart() == alone_first)
                    })
                };
                while writers.state().waiting == 0 {
                    std::thread::yield_now();
                }
                std::thread::sleep(Duration::from_millis(100));
                assert!(!waiter.is_finished());
                drop(mine);
                assert!(waiter.join().unwrap());
            });
        }
    }

    /// A circle through a lock of the title's, which nothing here can see: it ends, and no table
    /// is written apart after it.
    #[test]
    fn a_circle_through_a_lock_of_the_titles_ends_and_all_are_written_alone_after() {
        within(30, || {
            let writers: Arc<Writers<2>> = Arc::new(Writers::new(Duration::from_millis(200)));
            prove(&writers, 0);
            prove(&writers, 1);
            let titles = Arc::new(Mutex::new(()));
            let both = Arc::new(Barrier::new(2));
            let other = {
                let (writers, titles, both) = (writers.clone(), titles.clone(), both.clone());
                std::thread::spawn(move || {
                    let mine = writers.claim(1, 2, true, || false, || {});
                    both.wait();
                    both.wait();
                    drop(titles.lock().unwrap());
                    drop(mine);
                })
            };
            let mine = writers.claim(0, 1, true, || false, || {});
            both.wait();
            let lock = titles.lock().unwrap();
            both.wait();
            assert!(matches!(writers.claim(1, 1, true, || false, || {}), Claim::Stuck));
            drop(lock);
            drop(mine);
            other.join().unwrap();
            assert!(matches!(writers.claim(0, 1, true, || false, || {}), Claim::Mine(w) if !w.apart()));
        });
    }
}
