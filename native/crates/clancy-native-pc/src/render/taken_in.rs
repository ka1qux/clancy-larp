//! What NVIDIA's driver leaves to whoever sets a pipeline is done beside the frame (`docs/PC_RENDER.md`, "New versions").
//!
//! For minutes after pipelines were made the driver compiles their programs again behind the game, better fitted to how they are used. A new version only
//! counts from the next time on that a list has the pipeline set, and whoever sets it then does the rest of the work: some milliseconds, on a thread that
//! records a frame. So while the driver is at it a thread of ours sets every pipeline that was drawn with lately, again and again, in a list nobody runs.
//! It comes round every few milliseconds and a frame takes longer, so it mostly meets what is new first. It never is the first to set a pipeline at all
//! ([`super::pipelines::Made::set`] says why that is done alone).
//!
//! That first time is another piece of work the driver leaves to whoever does it. Whoever made the pipeline does it now, before anybody else has it; not
//! while the card's memory is short, for then nothing is put there that no draw may ever want.
//!
//! `CLANCY_NATIVE_TAKEN_IN`: on by itself with NVIDIA's cards under Windows alone, as no other driver is known to do this; `0`: whoever draws does both, as
//! it was; `1`: with any card. Nothing of this is done while lists are looked into ([`looked_into`]).
//!
//! Whoever draws looks at the processor's clock before and after, with every card and every switch, so that the log says how many long ones were left to
//! him, and the line of a long frame that it was this.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

use super::slow::{self, On};

const SWITCH: &str = "CLANCY_NATIVE_TAKEN_IN";
/// The driver is at it if its threads worked for so many milliseconds a second lately.
const AT_IT: f64 = 2.0;
/// And so long after that: how much they work is known every five seconds.
const AFTER: Duration = Duration::from_secs(6);
/// Which pipelines there are to set is asked again after so long.
const ASKED: Duration = Duration::from_secs(1);
/// Between two rounds, at the least and by what the last one took.
const REST: Duration = Duration::from_millis(2);
const RESTS: u32 = 4;
/// Whoever sets one for longer than this took something in. (Usually it is a fraction of a microsecond.)
const LONG: Duration = Duration::from_micros(500);

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| is_on(std::env::var(SWITCH).ok().as_deref(), super::card::nvidia() && !crate::panels::on_wine()))
}

fn is_on(asked: Option<&str>, by_itself: bool) -> bool {
    match asked.map(str::trim).filter(|v| !v.is_empty()) {
        None => by_itself,
        Some(v) => !["0", "off", "false", "no"].iter().any(|no| v.eq_ignore_ascii_case(no)),
    }
}

/// Whether somebody looks into what lists do: one that is written down or timed, or a runtime that keeps their commands. What is set here would be among it.
fn looked_into() -> bool {
    super::listing::on() || super::clock::running().is_some() || super::crash::on()
}

/// Whether whoever makes a pipeline leaves it to the first draw to set it, for now.
pub(super) fn left_to_draws() -> bool {
    looked_into() || super::card::short()
}

/// How many were taken in, for how long in all, and the longest (microseconds).
struct Count([AtomicU64; 3]);

impl Count {
    const fn new() -> Count {
        Count([const { AtomicU64::new(0) }; 3])
    }

    fn one(&self, took: Duration) {
        let us = took.as_micros() as u64;
        self.0[0].fetch_add(1, Relaxed);
        self.0[1].fetch_add(us, Relaxed);
        self.0[2].fetch_max(us, Relaxed);
    }

    /// Since the last time.
    fn take(&self) -> Option<String> {
        let [n, all, longest] = self.0.each_ref().map(|n| n.swap(0, Relaxed));
        let ms = |us: u64| us as f64 / 1000.0;
        (n > 0).then(|| format!("{n}, {:.1} ms in all, the longest {:.1}", ms(all), ms(longest)))
    }
}

/// New versions, and new pipelines, by ours and by whoever drew.
static BESIDE: Count = Count::new();
static FIRST: Count = Count::new();
static BY_DRAWS: Count = Count::new();
static FIRST_BY_DRAWS: Count = Count::new();

/// A list that is never run.
pub(super) struct Lane {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
}

impl Lane {
    pub(super) fn new(device: &ID3D12Device) -> windows::core::Result<Lane> {
        // SAFETY: plain calls; the list is closed, as [`Self::round`] finds it.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.Close()?;
            Ok(Lane { allocator, list })
        }
    }

    /// Sets one that nobody else has yet.
    pub(super) fn first(&self, state: &ID3D12PipelineState) -> windows::core::Result<Duration> {
        self.round(std::slice::from_ref(state), &mut |took| FIRST.one(took))
    }

    /// Sets each of them once. `long` hears of those that took long.
    fn round(&self, states: &[ID3D12PipelineState], long: &mut dyn FnMut(Duration)) -> windows::core::Result<Duration> {
        // SAFETY: a list of our own that the card never gets, so it is through with it; the states live meanwhile.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            let began = Instant::now();
            let mut last = began;
            for state in states {
                self.list.SetPipelineState(state);
                let now = Instant::now();
                let took = now.saturating_duration_since(std::mem::replace(&mut last, now));
                if took >= LONG {
                    long(took);
                }
            }
            self.list.Close()?;
            Ok(began.elapsed())
        }
    }
}

/// The thread's work. `in_use`: the pipelines drawn with lately.
pub(super) fn work(device: &ID3D12Device, in_use: &dyn Fn() -> Vec<ID3D12PipelineState>) {
    clock_runs();
    if !on() {
        return;
    }
    let lane = match Lane::new(device) {
        Ok(lane) => lane,
        Err(e) => return tracing::warn!("PC renderer: the driver's new versions of programs are left to whoever draws: {e}"),
    };
    tracing::info!("PC renderer: the driver's new versions of programs are taken in beside the frame ({SWITCH})");
    let (mut states, mut asked, mut at_it) = (Vec::new(), None::<Instant>, None::<Instant>);
    loop {
        if super::driver::lately() >= AT_IT {
            at_it = Some(Instant::now());
        }
        if at_it.is_none_or(|at| at.elapsed() >= AFTER) || looked_into() || !super::frames::world_drawn() {
            (states, asked) = (Vec::new(), None);
            std::thread::sleep(ASKED / 4);
            continue;
        }
        if asked.is_none_or(|at| at.elapsed() >= ASKED) {
            (states, asked) = (in_use(), Some(Instant::now()));
        }
        match lane.round(&states, &mut |took| BESIDE.one(took)) {
            Ok(took) => std::thread::sleep((took * RESTS).max(REST)),
            Err(e) => return tracing::warn!("PC renderer: the driver's new versions of programs are left to whoever draws from here on: {e}"),
        }
    }
}

// ---- Whoever draws -------------------------------------------------------------------------------------------------------------------------

/// Ticks of the processor's clock in [`LONG`] (nought: not known yet).
static TICKS: AtomicU64 = AtomicU64::new(0);

fn clock() -> u64 {
    // SAFETY: every processor of this kind has it.
    unsafe { std::arch::x86_64::_rdtsc() }
}

fn clock_runs() {
    let (at, from) = (Instant::now(), clock());
    std::thread::sleep(Duration::from_millis(20));
    let ticks = clock().saturating_sub(from) as f64 / at.elapsed().as_secs_f64();
    TICKS.store((ticks * LONG.as_secs_f64()) as u64, Relaxed);
}

/// A draw is about to set its pipeline.
#[inline]
pub(super) fn begins() -> u64 {
    clock()
}

/// It has. `first`: no list had it set before; `told`: somebody else notes how long that took.
#[inline]
pub(super) fn is_over(began: u64, first: bool, told: bool) {
    let (gone, long) = (clock().saturating_sub(began), TICKS.load(Relaxed));
    if long != 0 && gone >= long {
        took_in(gone as f64 / long as f64, first, told);
    }
}

#[cold]
fn took_in(times: f64, first: bool, told: bool) {
    let took = LONG.mul_f64(times);
    if first { &FIRST_BY_DRAWS } else { &BY_DRAWS }.one(took);
    if !told {
        slow::spent(On::Driver, took);
    }
}

/// What was taken in since the last line, for the log.
pub(crate) fn line() -> Option<String> {
    let all = [&BESIDE, &BY_DRAWS, &FIRST, &FIRST_BY_DRAWS].map(Count::take);
    all.iter().any(Option::is_some).then(|| {
        let [beside, by_draws, first, first_by_draws] = all.map(|count| count.unwrap_or_else(|| "none".to_owned()));
        format!(
            "PC renderer: the driver's work left to who sets a pipeline, calls over {LONG:?}: of those set before, beside the frame {beside}; by whoever drew {by_draws}; of new ones, \
             by who made them {first}; by whoever drew {first_by_draws}"
        )
    })
}

/// So many rounds over these, while `others` do something on another thread. How long they took.
#[cfg(test)]
pub(super) fn rounds(device: &ID3D12Device, states: &[ID3D12PipelineState], n: u32, others: impl FnOnce() + Send) -> Duration {
    let lane = Lane::new(device).expect("a list");
    std::thread::scope(|s| {
        s.spawn(others);
        (0..n).map(|_| lane.round(states, &mut |_| ()).expect("a round")).sum()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_on_by_itself_with_one_makers_cards_alone() {
        assert_eq!([true, false].map(|nvidia| is_on(None, nvidia)), [true, false]);
        assert_eq!([Some("0"), Some(" off "), Some("1"), Some("")].map(|asked| is_on(asked, true)), [false, false, true, true]);
        assert_eq!([Some("0"), Some("1"), Some("")].map(|asked| is_on(asked, false)), [false, true, false]);
    }

    #[test]
    fn what_took_long_is_counted_once() {
        let count = Count::new();
        assert_eq!(count.take(), None);
        [700, 2_600, 1_000].into_iter().for_each(|us| count.one(Duration::from_micros(us)));
        assert_eq!(count.take().as_deref(), Some("3, 4.3 ms in all, the longest 2.6"));
        assert_eq!(count.take(), None);
    }

    #[test]
    fn a_draw_that_takes_long_is_known_by_the_clock() {
        clock_runs();
        let of_driver = || slow::sums()[On::Driver as usize];
        let (before, began) = (of_driver(), begins());
        std::thread::sleep(4 * LONG);
        is_over(began, false, false);
        assert!(of_driver() - before >= 3 * LONG.as_nanos() as u64);
        let times = 1_000_000u32;
        let at = Instant::now();
        (0..times).for_each(|_| is_over(begins(), false, false));
        println!("a draw's look at the clock: {:.1} ns", at.elapsed().as_nanos() as f64 / f64::from(times));
    }
}
