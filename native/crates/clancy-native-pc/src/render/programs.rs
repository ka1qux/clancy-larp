//! The pipelines of the engine's pipeline objects ([`super::pipelines`] has them by description).
//!
//! The engine draws with an object of its device's; what it described when it created the object was written down then
//! ([`super::device::described`]). An object's address is used again when it is gone, so the description decides: another one at the same address
//! is another pipeline.
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use super::ahead::{Drawn, Wanted, may_fade};
use super::created;
use super::desc::Pipeline;
use super::fast::Map;
use super::light;
use super::pipelines::{KEPT, Made, Pipelines};
use super::slow::{self, On};

/// After so many turns what was drawn with in them is written down ([`Drawn::lately`]).
const LATELY: u32 = 120;

/// What the engine's object stands for.
pub(crate) struct Program {
    of: Pipeline,
    /// The engine's words for it.
    words: Arc<[u8]>,
    /// As drawn as a rule, and the form that leaves out pixels of each four ([`super::engine::quad_pixels`]).
    whole: Arc<Made>,
    quad: OnceLock<Arc<Made>>,
    /// The raw form of a dispatch behind the reflections ([`super::rr::raw`]).
    raw: Option<Arc<Made>>,
    pub(crate) samples: u32,
    pub(crate) sample_mask: u32,
    /// Which of the passes a player can leave out it is of ([`light::part_of`]).
    light: u8,
    /// What of ours follows it while rays find nothing.
    pub(crate) role: Option<super::recorder::estimate::Role>,
    /// Its dispatches are held to what a card may be given ([`super::runaway`]).
    pub(crate) bounded: bool,
    /// Each of its dispatches stands between two full barriers on Radeon ([`super::rays::far`]).
    pub(crate) alone: bool,
    /// Whether its draws wait for the ones before them ([`in_turn`]).
    pub(crate) in_turn: InTurn,
    /// It paints on a character, and its constants are at this entry ([`super::recorder::painted`]).
    pub(crate) paints: Option<u32>,
}

/// The mesh programs of the plants a car throws up in a field, and of the shadows lamps give to power cables.
const PLANTS_THROWN_UP: u64 = 0xb092_3317_5cb8_6373;
const CABLES_SHADOWS: u64 = 0x32c5_e0e6_2380_b489;
/// What is bent by bones, in the pass where the records of four players' RX 7600 had it as the draw the card stopped at.
const BENT_BY_BONES: u64 = 0x5987_4b28_fd64_363d;

/// Which draws of a program wait for the ones before them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InTurn {
    No,
    Every,
    /// Of those on a list of ours the first [`SOME`], then one in as many: a wait at each costs frames.
    Some,
}

/// See [`InTurn::Some`].
const SOME: u32 = 8;

impl InTurn {
    /// Whether the draw at hand waits. `drawn`: how many of the third kind the list has so far.
    pub(crate) fn waits(self, drawn: &mut u32) -> bool {
        match self {
            Self::No => false,
            Self::Every => true,
            Self::Some => {
                let n = std::mem::replace(drawn, drawn.wrapping_add(1));
                n < SOME || n.is_multiple_of(SOME)
            }
        }
    }
}

/// Whether the draws of a mesh program go one after the other: these three on an RX 7000 under Windows, where such draws are reported to stop the card. The
/// picture is the same. `CLANCY_NATIVE_PLANTS_IN_TURN`: `0` never, `1` on any card.
fn in_turn(mesh: Option<u64>) -> InTurn {
    let turn = match mesh {
        Some(PLANTS_THROWN_UP) => InTurn::Every,
        Some(CABLES_SHADOWS | BENT_BY_BONES) => InTurn::Some,
        _ => return InTurn::No,
    };
    static SWITCH: OnceLock<Option<bool>> = OnceLock::new();
    let asked = *SWITCH.get_or_init(|| match std::env::var("CLANCY_NATIVE_PLANTS_IN_TURN").ok()?.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    });
    if asked.unwrap_or_else(|| super::card::radeon() == Some(super::card::Radeon::Rdna3) && !crate::panels::on_wine()) { turn } else { InTurn::No }
}

/// The words the engine described an object with.
pub(crate) type Describe = Box<dyn Fn(usize) -> Option<Arc<[u8]>> + Send + Sync>;

/// The pipeline of a dispatch's raw form ([`super::pack::Pack::with_raw`]).
fn raw_form(of: &Pipeline) -> Pipeline {
    Pipeline { compute: of.compute.map(super::pack::raw_of), ..of.clone() }
}

/// The same of a compute program by its hash.
fn raw_shadow(hash: u64) -> Pipeline {
    Pipeline { compute: Some(super::pack::raw_of(hash)), mesh: None, vertex: None, pixel: None, graphics: None }
}

/// So much longer a draw waits for a second try of what the driver did not come back from.
const HELP: Duration = Duration::from_secs(20);

type Known = (Arc<[u8]>, Option<Arc<Program>>);

pub(crate) struct Programs {
    pub(crate) pipelines: Pipelines,
    /// Whether a compute program has a raw form that goes by [`super::rr::raw`].
    has_raw: Box<dyn Fn(u64) -> bool + Send + Sync>,
    /// The raw forms of the sun's and the lamps' shadows, by the program's own hash, if this run has them ([`super::rr::shadows`]).
    shadows: Vec<(u64, Arc<Made>)>,
    describe: Describe,
    by_object: RwLock<Map<usize, Known>>,
    /// Draws wait this long for a pipeline that is not made yet; then they are left out.
    wait: Duration,
    /// The list of what is drawn with, for the next start.
    drawn: Option<Drawn>,
    pub(crate) counts: Counts,
    failed: Mutex<Vec<String>>,
}

#[derive(Default)]
pub(crate) struct Counts {
    objects: AtomicU64,
    /// Objects nobody described, or whose description says something new.
    unknown: AtomicU64,
    /// Draws and dispatches left out because their pipeline was not there yet, and because there never will be one.
    pub(crate) late: AtomicU64,
    pub(crate) without: AtomicU64,
    waited_us: AtomicU64,
    /// Threads whose draw waits now.
    standing: AtomicU64,
}

impl Program {
    /// Its programs' hashes: compute, vertex, pixel.
    pub(super) fn hashes(&self) -> [Option<u64>; 3] {
        [self.of.compute, self.of.vertex, self.of.pixel]
    }

    /// Whether its first stage is a mesh program.
    pub(super) fn has_mesh(&self) -> bool {
        self.of.mesh.is_some()
    }

    /// Its programs' hashes, for people.
    pub(crate) fn names(&self) -> String {
        let of = &self.of;
        let mut names: Vec<String> = Vec::new();
        for (stage, hash) in [("cs", of.compute), ("ms", of.mesh), ("vs", of.vertex), ("ps", of.pixel)] {
            names.extend(hash.map(|h| format!("{stage}={h:016x}")));
        }
        names.join(" ")
    }
}

/// So many of this PC's own list are compiled in a start.
const A_START: usize = 256;

/// How many of `made` are, until it is `most`: behind that nobody asks for more.
fn some_of(made: impl Iterator<Item = bool>, most: usize) -> usize {
    made.filter(|made| *made).take(most).count()
}

impl Programs {
    pub(crate) fn new(pipelines: Pipelines, describe: Describe, wait: Duration) -> Programs {
        Programs { pipelines, has_raw: Box::new(|_| false), shadows: Vec::new(), describe, by_object: RwLock::default(), wait, drawn: None, counts: Counts::default(), failed: Mutex::default() }
    }

    /// With the raw forms of `pack`.
    pub(crate) fn with_raw_of(self, pack: Arc<super::pack::Pack>) -> Programs {
        let shadows: Vec<_> = super::rr::shadows::wanted().into_iter().map(|hash| (hash, self.pipelines.prepare_next(&raw_shadow(hash), false))).collect();
        // (The file is there for the shadows alone: the reflections stay as they are.)
        let reflections = shadows.is_empty() || super::rr::raw_asked();
        let has_raw = move |hash| reflections && !super::rr::shadows::is(hash) && pack.has_raw(hash, super::desc::Stage::Compute);
        Programs { has_raw: Box::new(has_raw), shadows, ..self }
    }

    /// Writes down from now on what is drawn with.
    pub(crate) fn noted_in(self, drawn: Option<Drawn>) -> Programs {
        Programs { drawn, ..self }
    }

    /// Makes what was drawn with in earlier runs, the first of `before` first, and leaves room for what is new. (Behind what a draw waits for.)
    pub(crate) fn ahead(&self, before: &[Wanted]) {
        before.iter().take(self.pipelines.most() * 3 / 4).for_each(|(of, quad)| drop(self.pipelines.prepare(of, *quad)));
    }

    /// Makes what runs usually draw with ([`super::usual`]), as far as the room of [`Self::ahead`] goes, behind the `before` of this PC's own runs.
    /// Those.
    pub(crate) fn usual(&self, lists: &[std::path::PathBuf], before: &[Wanted]) -> Vec<Wanted> {
        let room = (self.pipelines.most() * 3 / 4).saturating_sub(before.len());
        let mut all = super::usual::wanted(lists, before);
        // (One that is not on disk would be compiled beside the game. That is for the step before play.)
        all.retain(|(of, quad)| self.pipelines.missing(of, *quad).is_ok_and(|(what, _)| what == super::pipelines::Missing::Nothing));
        all.truncate(room);
        all.iter().for_each(|(of, quad)| drop(self.pipelines.prepare(of, *quad)));
        all
    }

    /// The engine has just created what no list knows ([`super::met`]): made now, not when a draw stands still for it.
    pub(crate) fn soon(&self, of: &Pipeline) {
        // (Not behind the thousands a start makes ahead: it is drawn with in the next frames, and takes up to half a second.)
        if self.pipelines.most() > KEPT && may_fade(of) {
            drop(self.pipelines.prepare_next(of, true));
        }
        drop(self.pipelines.prepare_next(of, false));
        let named = [("compute", of.compute), ("mesh", of.mesh), ("vertex", of.vertex), ("pixel", of.pixel)];
        let named: Vec<_> = named.iter().filter_map(|(stage, hash)| hash.map(|h| format!("{stage} {h:016x}"))).collect();
        tracing::info!("PC renderer: a pipeline no list has is made as soon as it was created: {}", named.join(" with "));
    }

    /// Has the driver compile what is in this PC's own list ([`super::met`]) and not kept yet: some pipelines more after each run, and no more than
    /// [`A_START`]. (After an update of the game the list may have nearly all there are: hours for this one thread.) How many that were.
    pub(crate) fn keep(&self, list: &Path) -> usize {
        let all = created::pipelines(list).unwrap_or_default();
        some_of(all.iter().map(|of| self.pipelines.keep(of, false) == Ok(true)), A_START)
    }

    /// A turn of the pipelines is over ([`Pipelines::turn`]). Now and then it is written down what was drawn with lately.
    ///
    /// # Safety
    /// As there.
    pub(crate) unsafe fn turn(&self, through: &dyn Fn(Instant) -> bool) {
        // SAFETY: the caller's.
        let now = unsafe { self.pipelines.turn(through) };
        if now.is_multiple_of(LATELY)
            && let Some(d) = &self.drawn
        {
            d.lately(&self.pipelines.wanted_since(now - LATELY));
        }
    }

    fn note(&self, of: &Pipeline, quad: bool, words: &[u8]) {
        if let Some(d) = &self.drawn {
            d.note(of, quad, words);
        }
    }

    /// What an API object of the engine's draws with. `None`: nobody knows it.
    pub(crate) fn of(&self, object: usize) -> Option<Arc<Program>> {
        let words = (self.describe)(object)?;
        if let Some((w, p)) = self.by_object.read().unwrap_or_else(|e| e.into_inner()).get(&object)
            && Arc::ptr_eq(w, &words)
        {
            return p.clone();
        }
        let program = match created::pipeline(&words) {
            Ok(of) => {
                let whole = self.pipelines.get(&of, false);
                self.note(&of, false, &words);
                // (Not noted: the list is of what the engine described.)
                let raw = of.compute.filter(|&hash| (self.has_raw)(hash)).map(|_| self.pipelines.get(&raw_form(&of), false));
                let (samples, sample_mask) = of.graphics.as_ref().map_or((1, 1), |g| (g.samples.Count.max(1), g.sample_mask));
                self.counts.objects.fetch_add(1, Relaxed);
                let light = light::part_of(&of);
                Some(Arc::new(Program { light, role: super::recorder::estimate::role_of(&of), bounded: super::runaway::bounds(of.compute), alone: super::rays::far::gathers(of.compute), in_turn: in_turn(of.mesh), paints: super::recorder::painted::paints(&whole.plan), of, words: words.clone(), whole, quad: OnceLock::new(), raw, samples, sample_mask }))
            }
            Err(why) => {
                self.counts.unknown.fetch_add(1, Relaxed);
                self.say(&format!("a pipeline's description: {why}"));
                None
            }
        };
        self.by_object.write().unwrap_or_else(|e| e.into_inner()).insert(object, (words, program.clone()));
        program
    }

    /// The raw form of a program of the sun's or the lamps' shadows, if this run has it and the driver has made it. It stays for a while then.
    pub(crate) fn shadow(&self, hash: u64) -> Option<&Arc<Made>> {
        let (_, made) = self.shadows.iter().find(|s| s.0 == hash)?;
        if self.pipelines.want(made) {
            return Some(made);
        }
        match made.failed() {
            Some(why) => self.say(why),
            // (Its state may have gone while nobody wanted it.)
            None => drop(self.pipelines.get(&raw_shadow(hash), false)),
        }
        None
    }

    /// The pipeline to draw with now. `None`: not yet, or never (counted), or the player wants none of it.
    pub(crate) fn ready<'a>(&self, p: &'a Program, quad: bool) -> Option<&'a Arc<Made>> {
        if light::left_out(p.light) {
            return None;
        }
        // (Until it is made, and if it never is, the usual one goes on.)
        if let Some(raw) = p.raw.as_ref().filter(|_| super::rr::raw()) {
            if self.pipelines.want(raw) {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::info!("Ray Reconstruction: the programs behind the reflections run in their raw forms"));
                return Some(raw);
            }
            if raw.failed().is_none() {
                // (Its state may have gone while nobody wanted it.)
                let _ = self.pipelines.get(&raw_form(&p.of), false);
            }
        }
        let with_mask = || {
            self.note(&p.of, true, &p.words);
            self.pipelines.get(&p.of, true)
        };
        let made = if quad { p.quad.get_or_init(with_mask) } else { &p.whole };
        if self.pipelines.want(made) {
            return Some(made);
        }
        if let Some(why) = made.failed() {
            self.counts.without.fetch_add(1, Relaxed);
            self.say(why);
            return None;
        }
        // (It may only have been asked for ahead of its time, or its state went because nobody wanted it for long: now it is wanted.)
        let _ = self.pipelines.get(&p.of, quad);
        self.pipelines.help(made);
        if let Some(of) = made.stuck() {
            self.counts.late.fetch_add(1, Relaxed);
            self.say(&format!("{of}: the driver has been compiling it for more than half a minute; what it draws is left out until it is there"));
            return None;
        }
        let began = Instant::now();
        self.counts.standing.fetch_add(1, Relaxed);
        let mut there = !self.wait.is_zero() && made.wait(self.wait).is_some();
        // What the engine draws once only, such as what its light is read from, is gone for good when it is left out: so the second try is waited for.
        if !there && !self.wait.is_zero() && made.failed().is_none() {
            self.pipelines.help(made);
            there = made.being_helped() && made.wait(HELP).is_some();
        }
        self.counts.standing.fetch_sub(1, Relaxed);
        self.counts.waited_us.fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        slow::spent(On::Programs, began.elapsed());
        if !there {
            // (Whoever asks only once would else never hear why.)
            made.failed().inspect(|why| self.say(why));
            self.counts.late.fetch_add(1, Relaxed);
        }
        there.then_some(made)
    }

    /// Why pipelines will not draw.
    #[cfg(test)]
    pub(crate) fn why(&self) -> Vec<String> {
        self.failed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn say(&self, why: &str) {
        let mut f = self.failed.lock().unwrap_or_else(|e| e.into_inner());
        if f.len() < 40 && !f.iter().any(|w| w == why) {
            tracing::warn!(why, "PC renderer: a pipeline that will not draw");
            f.push(why.to_owned());
        }
    }

    pub(crate) fn waiting(&self) -> u64 {
        self.pipelines.stats().waiting
    }

    /// How draws wait, for the player ([`crate::panels::building`]).
    pub(super) fn waits(&self) -> crate::panels::building::Counts {
        let s = self.pipelines.stats();
        let [standing, waited] = [&self.counts.standing, &self.counts.waited_us].map(|n| n.load(Relaxed));
        crate::panels::building::Counts { standing, waited, compiled: s.made.saturating_sub(s.from_disk), loaded: s.from_disk }
    }

    /// Draws left out until their pipeline was there, and pipelines made.
    pub(super) fn late(&self) -> u64 {
        self.counts.late.load(Relaxed)
    }

    pub(super) fn made(&self) -> u64 {
        self.pipelines.stats().made
    }

    pub(crate) fn line(&self) -> String {
        let (c, s) = (&self.counts, self.pipelines.stats());
        let n = |v: &AtomicU64| v.load(Relaxed);
        format!(
            "pipelines: {} objects of the engine's ({} not understood), {} made in {:.0} ms of threads (longest {:.0} ms), {} of them from disk in {:.0} ms, {} gone again ({} \
             may stay), {} waiting, {} failed; \
             {} draws left out until theirs is there, {} for good; waited {} ms, {} of them were being made ahead; {} root signatures; {}; {} drawn with so far, in all runs",
            n(&c.objects),
            n(&c.unknown),
            s.made,
            s.milliseconds,
            s.longest_milliseconds,
            s.from_disk,
            s.from_disk_milliseconds,
            s.gone,
            self.pipelines.most(),
            s.waiting,
            s.failed,
            n(&c.late),
            n(&c.without),
            n(&c.waited_us) / 1000,
            s.raised,
            s.signatures,
            self.pipelines.kept(),
            self.drawn.as_ref().map_or(0, Drawn::len)
        )
    }
}

#[cfg(test)]
mod keep_tests {
    use super::*;

    #[test]
    fn a_long_list_of_this_pc_does_not_hold_a_start_up() {
        let asked = std::cell::Cell::new(0);
        let list = (0..95_000).map(|i| {
            asked.set(asked.get() + 1);
            i % 2 == 0
        });
        assert_eq!((some_of(list, A_START), asked.get()), (A_START, 2 * A_START - 1));
        assert_eq!(some_of([true, false, true].into_iter(), A_START), 2);
    }
}

#[cfg(test)]
mod turn_tests {
    use super::super::card::{self, Radeon};
    use super::*;

    /// The draws of three mesh programs wait on an RX 7000 alone: all of the plants', and of the two others the first eight of a list, then one in eight.
    #[test]
    fn plants_and_cables_shadows_are_drawn_in_turn_on_an_rx_7000() {
        if std::env::var_os("CLANCY_NATIVE_PLANTS_IN_TURN").is_some() || crate::panels::on_wine() {
            return;
        }
        let said = |card| {
            card::TEST_RADEON.set(card);
            let said = [Some(PLANTS_THROWN_UP), Some(CABLES_SHADOWS), Some(BENT_BY_BONES), Some(1), None].map(in_turn);
            card::TEST_RADEON.set(None);
            said
        };
        for card in [Some(Radeon::Rdna2), Some(Radeon::Later)] {
            assert_eq!(said(card), [InTurn::No; 5], "{card:?}");
        }
        assert_eq!(said(Some(Radeon::Rdna3)), [InTurn::Every, InTurn::Some, InTurn::Some, InTurn::No, InTurn::No]);
        let mut drawn = 0;
        for n in 0..40 {
            // (Others in between do not count.)
            assert!(InTurn::Every.waits(&mut drawn) && !InTurn::No.waits(&mut drawn));
            assert_eq!(InTurn::Some.waits(&mut drawn), n < 8 || n % 8 == 0, "draw {n}");
        }
    }
}
