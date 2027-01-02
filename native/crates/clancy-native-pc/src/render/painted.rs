//! What is painted on a character waits for its pictures (`docs/PC_RENDER.md`, "Work that is done only once").
//!
//! The engine paints a character's tattoos, dirt and badges once, while it loads, and keeps what came of it. The programs that do so (315 that bake, 17
//! that blend) have no picture in a table: they look each up in the heap by a number, those underneath by numbers in the draw's constants and those of
//! every layer by numbers in its record. [`Recorder::bring`] sees none of these. A slot whose picture is still on its way to the card shows what was in
//! it before, which is another picture as often as not, or nothing; and that stayed on the character until it was painted again.
//!
//! So the numbers are read here as the program reads them, and the draw is not recorded before every slot they name shows its own picture.
//! `CLANCY_NATIVE_PAINT_WAITS=0`: it does not wait, and the log still counts what it would have waited for.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use super::super::desc::Stage;
use super::super::plan::Plan;
use super::super::views::Named;
use super::*;

/// The constants' dwords: how many records there are in all, the number of the first picture underneath (five of them, four dwords apart), the first
/// record of this draw, and the one behind its last.
pub(super) const RECORDS: usize = 0;
const UNDERNEATH: usize = 8;
pub(super) const FIRST: usize = 30;
pub(super) const END: usize = 31;
/// The constants as far as they are read here, in dwords.
pub(super) const CONSTANTS: usize = 32;
/// The bytes of a layer's record, and how many of its dwords are read here: the numbers of its five pictures are four dwords apart.
pub(super) const RECORD: u64 = 304;
pub(super) const LAYER: usize = 17;
pub(super) const PICTURES: usize = 5;
/// The bits of such a dword that are the number.
const NUMBER: u32 = 0x07ff_ffff;
/// The program goes through no more records.
const MOST: u32 = 128;
/// The title's table with both, and the entry of the records.
pub(super) const TABLE: u8 = 1;
const LAYERS: u32 = 0;
/// So long do all such draws of a frame wait at the most. (Most wait for nothing, the others a few milliseconds.)
const LONGEST: Duration = Duration::from_millis(250);

/// The entry of [`TABLE`] with the constants, if the pipeline paints on a character. They are known by what they read: all 332 of the game read this, and
/// no other program does.
pub(crate) fn paints(plan: &Plan) -> Option<u32> {
    let p = plan.stages.iter().find(|s| matches!(s.stage, Stage::Pixel | Stage::Quad) && !s.cbvs.is_empty())?;
    let [c] = &p.cbvs[..] else { return None };
    let alone = p.uavs.is_empty() && p.samplers.is_empty() && p.structures.is_empty() && p.root_srvs.is_empty() && p.root_uavs.is_empty();
    let mut raw = p.raw_srvs.iter().map(|v| (v.slot, v.entry)).chain(p.srvs.iter().flat_map(|r| &r.views).map(|(_, v)| (v.slot, if v.shape & 0x3f == 11 { v.entry } else { NONE })));
    let layers = raw.next() == Some((TABLE, LAYERS)) && raw.next().is_none();
    (alone && layers && c.slot == TABLE && matches!((c.entry, c.end), (3, 128) | (1 | 2, 136))).then_some(c.entry)
}

/// The numbers of the pictures such a draw may look at. `layer`: the first dwords of a record. `None`: a record has no memory the processor sees.
pub(super) fn pictures(constants: &[u32; CONSTANTS], mut layer: impl FnMut(u32) -> Option<[u32; LAYER]>) -> Option<Painted> {
    let (first, end) = (constants[FIRST], constants[END]);
    let mut all: Vec<u32> = (0..PICTURES).map(|n| constants[UNDERNEATH + 4 * n]).collect();
    // (Without a layer only the first ones are looked at. A layer may have a mask behind it, which is the next record, also behind the last.)
    let last = if first < end { end.saturating_add(1).min(first.saturating_add(MOST + 1)).min(constants[RECORDS].max(end)) } else { first };
    let mut blank = 0;
    for n in first..last {
        let words = layer(n)?;
        blank += u64::from((0..PICTURES).all(|n| words[4 * n] & NUMBER == 0));
        all.extend((0..PICTURES).map(|n| words[4 * n]));
    }
    all.iter_mut().for_each(|n| *n &= NUMBER);
    all.retain(|&n| n != 0 && n < TITLE);
    all.sort_unstable();
    all.dedup();
    Some(Painted { slots: all, layers: u64::from(last - first), blank })
}

/// What a draw looks at.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Painted {
    pub(super) slots: Vec<u32>,
    pub(super) layers: u64,
    /// Layers that name no picture. (If that is nearly every one, the card writes the records itself and the processor does not see them.)
    pub(super) blank: u64,
}

pub(super) static DRAWS: AtomicU64 = AtomicU64::new(0);
pub(super) static NAMED: AtomicU64 = AtomicU64::new(0);
pub(super) static DRAWN: AtomicU64 = AtomicU64::new(0);
pub(super) static BLANK: AtomicU64 = AtomicU64::new(0);
/// Pictures on their way when a draw wanted them: that came, and that did not in time.
pub(super) static CAME: AtomicU64 = AtomicU64::new(0);
pub(super) static LATE: AtomicU64 = AtomicU64::new(0);
/// Those with nothing to show that are not on their way either.
pub(super) static MISSING: AtomicU64 = AtomicU64::new(0);
/// Draws whose numbers could not be read.
pub(super) static UNREAD: AtomicU64 = AtomicU64::new(0);
pub(super) static WAITED: AtomicU64 = AtomicU64::new(0);
pub(super) static MOST_WAITED: AtomicU64 = AtomicU64::new(0);

/// For the log.
pub(crate) fn line() -> Option<String> {
    let [draws, layers, blank, named, came, late, missing, unread] = [&DRAWS, &DRAWN, &BLANK, &NAMED, &CAME, &LATE, &MISSING, &UNREAD].map(|n| n.load(Relaxed));
    let [all, most] = [&WAITED, &MOST_WAITED].map(|n| n.load(Relaxed) as f64 / 1000.0);
    (draws != 0).then(|| format!(
        "painted on characters: {draws} draws of {layers} layers ({blank} without a picture) with {named} pictures, {came} of them on their way and waited for, {late} on their way and not there in time, \
         {missing} that were not there at all ({all:.1} ms in all, the longest {most:.1}); {unread} draws whose pictures nobody could tell"
    ))
}

fn waits() -> bool {
    #[cfg(test)]
    if IMPATIENT.get() {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::super::stays_on("CLANCY_NATIVE_PAINT_WAITS"))
}

/// A few of each kind are told one by one.
fn tell(what: &str, slot: u32, said: impl FnOnce() -> String) {
    static LEFT: AtomicU32 = AtomicU32::new(40);
    if LEFT.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok() {
        tracing::info!("PC renderer: a character is painted with a picture that {what}: slot {slot}: {}", said());
    }
}

/// How much of [`LONGEST`] the draws of `frame` have left, and `took` more of it is gone.
fn left(frame: u64, took: Duration) -> Duration {
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((0, Duration::ZERO));
    let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
    if spent.0 != frame {
        *spent = (frame, Duration::ZERO);
    }
    spent.1 += took;
    LONGEST.saturating_sub(spent.1)
}

impl Recorder {
    /// The draw at hand paints on a character, with its constants at entry `constants`: whatever it looks at is there when this returns, or does not come.
    ///
    /// # Safety
    /// As [`Self::says`].
    #[cold]
    pub(super) unsafe fn pictures_come(&mut self, constants: u32) {
        DRAWS.fetch_add(1, Relaxed);
        // SAFETY: the caller's.
        let Some(painted) = (unsafe { self.painted_with(constants) }) else {
            UNREAD.fetch_add(1, Relaxed);
            return;
        };
        NAMED.fetch_add(painted.slots.len() as u64, Relaxed);
        DRAWN.fetch_add(painted.layers, Relaxed);
        BLANK.fetch_add(painted.blank, Relaxed);
        let (views, frame) = (&self.r.views, self.r.space.frames());
        let began = Instant::now();
        let until = began + if waits() { left(frame, Duration::ZERO) } else { Duration::ZERO };
        let mut waited = false;
        for slot in painted.slots {
            match views.comes(slot, until) {
                Named::There => {}
                Named::Came => {
                    waited = true;
                    CAME.fetch_add(1, Relaxed);
                }
                Named::Late => {
                    waited = true;
                    LATE.fetch_add(1, Relaxed);
                    tell("is still on its way", slot, || views.files.said_of(slot));
                }
                Named::Missing => {
                    MISSING.fetch_add(1, Relaxed);
                    tell("is not there", slot, || views.files.said_of(slot));
                }
            }
        }
        if waited {
            let took = began.elapsed();
            left(frame, took);
            WAITED.fetch_add(took.as_micros() as u64, Relaxed);
            MOST_WAITED.fetch_max(took.as_micros() as u64, Relaxed);
            slow::spent(slow::On::Textures, took);
        }
    }

    /// The numbers of the pictures such a draw may look at, as the program reads them.
    ///
    /// # Safety
    /// As [`Self::says`].
    unsafe fn painted_with(&mut self, constants: u32) -> Option<Painted> {
        // SAFETY: the caller's; words of ours that are as long as is said.
        unsafe {
            let i = Pipe::Graphics.roots(self.ctx)?.table_at(TABLE)?;
            let [c, l] = [constants, LAYERS].map(|entry| self.cell(0, i, entry).record);
            if c == 0 || l == 0 {
                return None;
            }
            let (at, size) = Views::constants_at(c)?;
            let (layers, bytes) = self.r.views.raw_bytes(l)?;
            let space = &self.r.space;
            let mut words = [0u32; CONSTANTS];
            if (size as usize) < 4 * CONSTANTS || !space.read(space.title_address(at), words.as_mut_ptr().cast(), 4 * CONSTANTS as u64) {
                return None;
            }
            pictures(&words, |n| {
                let (at, mut words) = (u64::from(n) * RECORD, [0u32; LAYER]);
                // (Behind the end of its view a program reads noughts.)
                (at + 4 * LAYER as u64 > bytes || space.read(layers + at, words.as_mut_ptr().cast(), 4 * LAYER as u64)).then_some(words)
            })
        }
    }
}

#[cfg(test)]
thread_local! {
    /// This thread's draws wait for nothing, as with `CLANCY_NATIVE_PAINT_WAITS=0`.
    pub(super) static IMPATIENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
