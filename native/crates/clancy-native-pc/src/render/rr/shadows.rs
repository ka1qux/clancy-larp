//! The shadows of the sun and of the lamps raw to Ray Reconstruction while that makes the pictures, and the game's own otherwise (`rr_raw_shadows`, off by
//! default; `docs/PC_RENDER.md`, "Raw shadows").
//!
//! Ray Reconstruction averages the noise of single rays over the frames by itself, but takes for part of the scene what a filter in front of it has
//! smeared over several pixels. So while it works, the programs of these shadows run in another form ([`super::super::pack::Pack::with_raw`]): traces with
//! no history and no filter, which write the final targets, and the passes that would only blur and copy after them are left out. When it does not (off
//! in the settings, another upscaler, the frames DLSS makes alone), the programs run as before. The sun's do so too while path tracing makes its shadows.
//!
//! The engine makes each of the two shadows with a chain of dispatches, traces first, one or two blurs last ([`Chain`]). A chain goes one way, and
//! which is asked anew at each. All the raw programs are made at the start ([`wanted`]); until the last of a chain's is there, that one goes as before.
//!
//! What is chosen counts from the next start ([`begins`]). Off, nothing is prepared, and a dispatch asks one word in memory ([`are_on`]).
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex};

use super::super::pipelines::Made;
use super::super::programs::Programs;

/// Which of them go raw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Off,
    Sun,
    All,
}

impl Mode {
    /// By the setting's number.
    fn of(value: Option<f64>) -> Mode {
        match value.unwrap_or(0.0) as u8 {
            0 => Mode::Off,
            1 => Mode::Sun,
            _ => Mode::All,
        }
    }

    fn covers(self, group: Group) -> bool {
        self == Mode::All || self == Mode::Sun && group == Group::Sun
    }

    fn held(at: &AtomicU8) -> Mode {
        Mode::of(Some(at.load(Relaxed).into()))
    }
}

/// What the player wants, and what this run has.
static ASKED: AtomicU8 = AtomicU8::new(0);
static MODE: AtomicU8 = AtomicU8::new(0);
/// Why this run has none though they were wanted at the start.
static NOT: Mutex<Option<&'static str>> = Mutex::new(None);

/// The player's choice: nothing or 0 none, 1 the sun's, 2 the lamps' too.
pub(crate) fn ask(value: Option<f64>) {
    let mode = Mode::of(value) as u8;
    if ASKED.swap(mode, Relaxed) != mode {
        let what = match Mode::held(&ASKED) {
            Mode::Off => "off",
            Mode::Sun => "the sun's are wanted",
            Mode::All => "the sun's and the lamps' are wanted",
        };
        tracing::info!("raw shadows: {what}");
    }
}

/// Whether the raw forms of their programs are to be there: some are wanted, and Ray Reconstruction is.
pub(super) fn wants() -> bool {
    Mode::held(&ASKED) != Mode::Off && super::ASKED.load(Relaxed)
}

/// Whether the programs of all that is wanted are `there`.
pub(in crate::render) fn whole(there: impl Fn(u64) -> bool) -> bool {
    let mode = Mode::held(&ASKED);
    Group::ALL.into_iter().filter(|group| mode.covers(*group)).flat_map(Group::hashes).all(there)
}

/// The same of every one there is.
#[cfg(test)]
pub(in crate::render) fn whole_of_all(there: impl Fn(u64) -> bool) -> bool {
    Group::ALL.into_iter().flat_map(Group::hashes).all(there)
}

/// Before the title runs: what was chosen counts from here on, if the raw forms are `there`.
pub(in crate::render) fn begins(there: impl Fn(u64) -> bool) {
    let mode = Mode::held(&ASKED);
    if mode == Mode::Off {
        return;
    }
    let why = if !super::ASKED.load(Relaxed) {
        "Ray Reconstruction was off when the game began"
    } else if !whole(there) {
        "their programs are not there (render.raw.pack)"
    } else {
        MODE.store(mode as u8, Relaxed);
        tracing::info!("raw shadows: {} raw while Ray Reconstruction makes the pictures, the game's own otherwise", if mode == Mode::Sun { "the sun's" } else { "the sun's and the lamps'" });
        return;
    };
    tracing::warn!("raw shadows: not in this run: {why}");
    *super::held(&NOT) = Some(why);
}

/// Whether any may go raw in this run. (One word, asked at every dispatch.)
#[inline]
pub(in crate::render) fn are_on() -> bool {
    MODE.load(Relaxed) != 0
}

/// What becomes of them now, for the menu.
pub(crate) fn status() -> String {
    let raw = Group::ALL.map(|group| Mode::held(&MODE).covers(group).then(|| Run::decode(group.run().last.load(Relaxed)).0));
    said(Mode::held(&ASKED), *super::held(&NOT), raw, super::super::pt::is_on())
}

/// `raw`: of the sun's and of the lamps' shadows, whether they are raw now; nothing for what this run has not.
fn said(asked: Mode, not: Option<&str>, raw: [Option<bool>; 2], traced: bool) -> String {
    match raw {
        [None, None] => match (asked, not) {
            (Mode::Off, _) => "Raw shadows are off".into(),
            (_, Some(why)) => format!("Raw shadows: not in this run: {why}"),
            (_, None) => "Raw shadows: from the next start".into(),
        },
        [sun, lamps] => {
            let now = |raw: bool| if raw { "raw" } else { "the game's own now, as Ray Reconstruction does not make the pictures" };
            let sun = sun.map(|raw| format!("the sun's are {}", if traced { "path traced" } else { now(raw) }));
            let lamps = lamps.map(|raw| format!("the lamps' are {}", now(raw)));
            format!("Raw shadows: {}", [sun, lamps].into_iter().flatten().collect::<Vec<_>>().join("; "))
        }
    }
}

/// Why this card cannot, as the key of a text; nothing where it can, or where that is not known yet.
pub(crate) fn not_here() -> Option<&'static str> {
    (super::super::card::get().is_some() && super::super::mfg::arch() == super::super::mfg::Arch::Other && super::there().is_err()).then_some("look.start.rr_raw_shadows.needs_rtx")
}

// ---- Whether Ray Reconstruction cleans the frame that is recorded ------------------------------------------------------------------------------

/// The frame it last made; nought since DLSS made one alone.
static LAST_FRAME: AtomicU64 = AtomicU64::new(0);

/// The picture of frame `now` was made: by Ray Reconstruction, or by something else.
pub(in crate::render) fn took(by_rays: bool, now: u64) {
    LAST_FRAME.store(if by_rays { now.max(1) } else { 0 }, Relaxed);
}

/// For so many frames the surfaces that were drawn still count.
const SURFACES: u64 = 4;

/// Whether it will make the picture of frame `now`, as far as that can be known: it made the one before (`last`), and the surfaces it wants were
/// `drawn`. In doubt it will not: raw shadows without it are grain, and smooth ones with it only a little softer. (The lists of a frame can be
/// recorded before the one ahead of it is shown, so one frame more is let pass. The other upscalers do not say that they took over: `last` stands
/// still then.)
fn goes_on(now: u64, last: u64, drawn: Option<u64>) -> bool {
    let within = |frame: u64, limit: u64| now.saturating_sub(frame) <= limit;
    last != 0 && within(last, 2) && drawn.is_some_and(|frame| within(frame, SURFACES))
}

/// Whether a chain of `group` that begins goes raw, where its programs are there (`ready`): Ray Reconstruction makes the picture (`makes`), and path
/// tracing (`traced`) does not make these shadows itself.
fn raw(group: Group, makes: bool, traced: bool, ready: impl FnOnce() -> bool) -> bool {
    makes && !(group == Group::Sun && traced) && ready()
}

// ---- The programs ------------------------------------------------------------------------------------------------------------------------------

/// The shadows that go raw, each made by a chain of programs of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Sun,
    Lamps,
}

/// Every program of the two chains, whose it is, its place there, and whether it has a raw form. The sun's three traces are at half, a quarter and an
/// eighth of the rays, the lamps' four at an eighth, a quarter, half and all of them. The sun's two blurs run raw instead of being left out: they
/// pass everything on as it is but skin, which they smooth for the engine's own pass for that.
const PROGRAMS: [(u64, Group, Part, bool); 17] = [
    (0xffd9_788b_a9fe_c033, Group::Sun, Part::Trace, true),
    (0x693d_1d78_7d4a_22eb, Group::Sun, Part::Trace, true),
    (0x7ec1_22fc_9eed_f367, Group::Sun, Part::Trace, true),
    (0xc256_ba4a_5ae0_7ebe, Group::Sun, Part::First, true),
    (0x58ea_f4a1_7110_2e0a, Group::Sun, Part::Last, true),
    // (Makes the blur's radius wider, three times.)
    (0x7f28_08ba_4a8c_e8ad, Group::Sun, Part::Skip, false),
    (0x96cc_b14e_f981_fd85, Group::Lamps, Part::Trace, true),
    (0x0e64_f14f_ae06_0d04, Group::Lamps, Part::Trace, true),
    (0x002e_93a6_cc2a_a355, Group::Lamps, Part::Trace, true),
    (0xdbdb_f362_9872_7135, Group::Lamps, Part::Trace, true),
    // (The two forms of their blur: of numbers as they are, and packed.)
    (0xb1eb_5db3_61c1_0621, Group::Lamps, Part::SkipLast, true),
    (0xc078_2359_1d4c_66c0, Group::Lamps, Part::Last, true),
    (0x07c9_3bfb_77fe_cebb, Group::Lamps, Part::Packed, false),
    (0x2818_f3c9_10f7_4e70, Group::Lamps, Part::Skip, false),
    (0x0354_6d9c_50d8_2518, Group::Lamps, Part::Skip, false),
    (0x2f01_0181_4913_d7df, Group::Lamps, Part::Skip, false),
    // (Clears what the blur was told.)
    (0x16a2_99aa_a23d_8bfb, Group::Lamps, Part::SkipAfter, false),
];

impl Group {
    const ALL: [Group; 2] = [Group::Sun, Group::Lamps];

    /// Its programs that have a raw form.
    fn hashes(self) -> impl Iterator<Item = u64> {
        PROGRAMS.into_iter().filter(move |p| p.1 == self && p.3).map(|p| p.0)
    }

    fn name(self) -> &'static str {
        match self {
            Group::Sun => "the sun's shadows",
            Group::Lamps => "the lamps' shadows",
        }
    }

    fn run(self) -> &'static Run {
        static RUN: [Run; 2] = [Run::new(), Run::new()];
        &RUN[self as usize]
    }
}

/// Whether the raw form of a program is for these shadows ([`super::raw`] says nothing of it then).
pub(in crate::render) fn is(hash: u64) -> bool {
    PROGRAMS.iter().any(|p| p.0 == hash)
}

/// The programs whose raw forms this run has to have made at the start.
pub(in crate::render) fn wanted() -> Vec<u64> {
    Group::ALL.into_iter().filter(|group| Mode::held(&MODE).covers(*group)).flat_map(Group::hashes).collect()
}

/// The place of a program in its group's chain.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    /// A trace with a raw version; begins a chain.
    Trace,
    /// Packed lamp trace (`07c93bfb77fecebb`): disables post-pass skipping for its chain so
    /// packed helpers and `c0782359` still run (while `c0782359` may still use its raw program).
    Packed,
    /// A pass of the engine's between traces and blur that has no raw form: left out while raw.
    Skip,
    /// The sun's blur along the rows (`c256ba4a5ae07ebe`): runs its raw program (skin-only bilateral
    /// pre-filter + raw passthrough for non-SSS) and pins the chain state for [`Part::Last`] so a
    /// split-list RR toggle between blur X and blur Y never mixes raw and game blurs.
    First,
    /// A final blur skipped in raw mode (`b1eb5db361c10621`), ending the chain (`Chain::Over`).
    /// Retains its raw program as fallback when post-pass skipping is off.
    SkipLast,
    /// A final blur that is not skipped (`58eaf4a171102e0a`, `c07823591d4c66c0`), ending the
    /// chain and using its raw program when raw.
    Last,
    /// A pass of the engine's that cleans up right after the final blur (`16a299aaa23d8bfb`), skipped when
    /// the chain is raw with post-pass skipping active.
    SkipAfter,
}

impl Part {
    /// Whether this pass can be left out when its chain runs raw.
    fn skippable(self) -> bool {
        matches!(self, Part::Skip | Part::SkipLast | Part::SkipAfter)
    }

    fn of(hash: u64) -> Option<(Group, Part)> {
        PROGRAMS.iter().find(|p| p.0 == hash).map(|p| (p.1, p.2))
    }
}

/// What a group's programs did in this run.
struct Run {
    /// How its last chain went ([`AS_BEFORE`], [`RAW`] or [`RAW_PACKED`]); nought before the first.
    last: AtomicU8,
    /// What the last [`Part::First`] went by, for its [`Part::Last`]: a change between the two never mixes a raw blur with the engine's, though they
    /// may be in lists of their own.
    blur: AtomicU8,
    changes: AtomicU64,
}

const AS_BEFORE: u8 = 1;
const RAW: u8 = 2;
const RAW_PACKED: u8 = 3;

impl Run {
    const fn new() -> Run {
        Run { last: AtomicU8::new(0), blur: AtomicU8::new(0), changes: AtomicU64::new(0) }
    }

    fn encode(raw: bool, skip_post: bool) -> u8 {
        match (raw, skip_post) {
            (false, _) => AS_BEFORE,
            (true, true) => RAW,
            (true, false) => RAW_PACKED,
        }
    }

    /// Whether raw, and whether what can be left out is.
    fn decode(code: u8) -> (bool, bool) {
        (matches!(code, RAW | RAW_PACKED), code == RAW)
    }

    /// How a part goes that has no trace before it in its list.
    fn last_for(&self, part: Part) -> (bool, bool) {
        let first = if part == Part::Last { self.blur.load(Acquire) } else { 0 };
        Self::decode(if first != 0 { first } else { self.last.load(Relaxed) })
    }

    /// A chain begins, `raw` or not.
    fn begins(&self, group: Group, raw: bool, skip_post: bool) -> bool {
        let before = self.last.swap(Self::encode(raw, skip_post), Relaxed);
        if before == 0 || (before != AS_BEFORE) != raw {
            let changes = self.changes.fetch_add(1, Relaxed) + 1;
            if changes <= 10 || changes.is_multiple_of(100) {
                tracing::info!(changes, "{}: {}", group.name(), if raw { "raw, Ray Reconstruction cleans them" } else { "as before" });
            }
        }
        raw
    }
}

/// How the programs of one group's shadows go that a list runs now.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Chain {
    /// None ran yet.
    #[default]
    Before,
    /// The chain is on its way: whether raw, and whether skippable post-passes are skipped.
    Runs { raw: bool, skip_post: bool },
    /// Its last blur ran (or was skipped): whether raw, and whether post-passes (including
    /// `SkipAfter`) are skipped.
    Over { raw: bool, skip_post: bool },
}

impl Chain {
    /// Checks whether `part` should be skipped before anything is set for it. Mutates the chain only when
    /// returning `true`; returning `false` leaves `self` unchanged so [`Self::step`]
    /// advances it exactly once.
    fn try_skip(self, part: Part, last: impl FnOnce() -> (bool, bool)) -> (Chain, bool) {
        if !part.skippable() {
            return (self, false);
        }
        let (raw, skip_post) = match (self, part) {
            (Chain::Runs { raw, skip_post }, _) => (raw, skip_post),
            (Chain::Over { raw, skip_post }, Part::SkipLast | Part::SkipAfter) => (raw, skip_post),
            (Chain::Before | Chain::Over { .. }, _) => last(),
        };
        if !(raw && skip_post) {
            return (self, false);
        }
        let next = if matches!(part, Part::SkipLast | Part::SkipAfter) {
            Chain::Over { raw: true, skip_post: true }
        } else {
            Chain::Runs { raw: true, skip_post: true }
        };
        (next, true)
    }

    /// The chain once `part` runs, and whether that goes raw. A trace that begins a chain asks
    /// `decide`; a blur/helper with no trace before it in its list goes as the `last` chain did,
    /// whose traces it most likely follows. A last blur or cleanup run after a last blur keeps
    /// the way: the same one run again (its dispatch was dropped, or comes in parts), the lamps'
    /// second form after the first, or `16a2_99aa` right after `b1eb_5db3`.
    fn step(self, part: Part, decide: impl FnOnce() -> bool, last: impl FnOnce() -> (bool, bool)) -> (Chain, bool) {
        let (raw, skip_post) = match (self, part) {
            (Chain::Runs { raw, .. }, Part::Packed) => (raw, false),
            (_, Part::Packed) => (decide(), false),
            (Chain::Runs { raw, skip_post }, _) => (raw, skip_post),
            (Chain::Over { raw, skip_post }, Part::Last | Part::SkipLast | Part::SkipAfter) => (raw, skip_post),
            (_, Part::Trace) => (decide(), true),
            (_, Part::Skip | Part::First | Part::SkipLast | Part::Last | Part::SkipAfter) => last(),
        };
        let next = if matches!(part, Part::Last | Part::SkipLast | Part::SkipAfter) {
            Chain::Over { raw, skip_post }
        } else {
            Chain::Runs { raw, skip_post }
        };
        (next, raw)
    }
}

// ---- The chains of a recorder --------------------------------------------------------------------------------------------------------------------

/// How the shadows go that a recorder makes now: the chain of each group, apart, for the engine may run both in one list.
///
/// The chains of one frame differ only where what [`goes_on`] says changes while its lists are recorded, and only for that frame: a raw blur passes
/// on what the engine's traces left, and the engine's blurs raw rays as it does its own.
#[derive(Default)]
pub(in crate::render) struct Chains([Chain; 2]);

/// What to do for a dispatch.
pub(in crate::render) enum Does<'a> {
    AsBefore,
    Nothing,
    /// The raw form.
    Raw(&'a Arc<Made>),
}

impl Chains {
    /// The engine's segment is over.
    pub(in crate::render) fn anew(&mut self) {
        self.0 = Default::default();
    }

    /// What to do for a dispatch of `hash` in frame `now`.
    pub(in crate::render) fn does<'a>(&mut self, hash: u64, programs: &'a Programs, now: u64) -> Does<'a> {
        let Some((group, part)) = Part::of(hash).filter(|(group, _)| Mode::held(&MODE).covers(*group)) else { return Does::AsBefore };
        let decide = |group: Group| {
            // (Each is asked for, that none goes because nobody wants it.)
            let ready = || group.hashes().fold(true, |all, hash| programs.shadow(hash).is_some() && all);
            raw(group, super::makes() && goes_on(now, LAST_FRAME.load(Relaxed), super::surfaces_drawn()), super::super::pt::is_on(), ready)
        };
        match self.next(group, part, group.run(), decide) {
            None => Does::Nothing,
            Some(true) => match programs.shadow(hash) {
                Some(made) => Does::Raw(made),
                None => Does::AsBefore,
            },
            Some(false) => Does::AsBefore,
        }
    }

    /// The chain of `group` goes on with `part`: whether that is raw. `None`: it is left out.
    fn next(&mut self, group: Group, part: Part, run: &Run, decide: impl FnOnce(Group) -> bool) -> Option<bool> {
        let chain = &mut self.0[group as usize];
        let (next, skipped) = chain.try_skip(part, || run.last_for(part));
        *chain = next;
        if skipped {
            return None;
        }
        let begins = || run.begins(group, decide(group), part != Part::Packed);
        let (next, raw) = chain.step(part, begins, || run.last_for(part));
        *chain = next;
        match part {
            Part::Packed if raw => _ = run.last.compare_exchange(RAW, RAW_PACKED, Relaxed, Relaxed),
            Part::First => {
                let skip_post = matches!(next, Chain::Runs { skip_post: true, .. });
                run.blur.store(Run::encode(raw, skip_post), Release);
            }
            Part::Last => run.blur.store(0, Release),
            _ => {}
        }
        Some(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a dispatch does.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Action {
        /// It is left out.
        Skipped,
        /// It runs, raw or not.
        Run(bool),
    }

    /// Runs `parts` of one group in one list through `try_skip`, then `step`.
    fn run_dispatch(parts: &[Part], answers: &[bool], last: (bool, bool)) -> Vec<Action> {
        let mut answers = answers.iter();
        let mut chain = Chain::default();
        let went = parts
            .iter()
            .map(|&part| {
                let (next, skipped) = chain.try_skip(part, || last);
                chain = next;
                if skipped {
                    return Action::Skipped;
                }
                let (next, raw) = chain.step(part, || *answers.next().expect("asked once a chain"), || last);
                chain = next;
                Action::Run(raw)
            })
            .collect();
        assert!(answers.next().is_none(), "every answer was asked for");
        went
    }

    #[test]
    fn sun_chain_skips_dilate_and_runs_raw_blurs_when_raw() {
        use Action::{Run, Skipped};
        use Part::{First, Last, Skip, Trace};
        let frame = [Trace, Trace, Trace, Skip, Skip, Skip, First, Last];
        assert_eq!(
            run_dispatch(&frame, &[true], (false, false)),
            [Run(true), Run(true), Run(true), Skipped, Skipped, Skipped, Run(true), Run(true)]
        );
        assert_eq!(run_dispatch(&frame, &[false], (true, true)), [Run(false); 8]);

        // Two frames in one list: raw then non-raw; repeated Last does not ask anew.
        let two = [Trace, Skip, First, Last, Last, Trace, Skip, First, Last];
        assert_eq!(
            run_dispatch(&two, &[true, false], (false, false)),
            [Run(true), Skipped, Run(true), Run(true), Run(true), Run(false), Run(false), Run(false), Run(false)]
        );
    }

    #[test]
    fn lamps_unpacked_chain_skips_all_seven_post_passes_when_raw() {
        use Action::{Run, Skipped};
        use Part::{Skip, SkipAfter, SkipLast, Trace};
        let frame = [
            Trace, Trace, Trace, Trace, // 96cc, 0e64, 002e, dbdb
            Skip, Skip, Skip, Skip, Skip, // 2818, 3x 0354, 2f01
            SkipLast,  // b1eb5db3
            SkipAfter, // 16a299aa
        ];
        assert_eq!(
            run_dispatch(&frame, &[true], (false, false)),
            [Run(true), Run(true), Run(true), Run(true), Skipped, Skipped, Skipped, Skipped, Skipped, Skipped, Skipped]
        );
        assert_eq!(run_dispatch(&frame, &[false], (true, true)), [Run(false); 11]);

        // Next frame starts with Trace and asks anew.
        let two = [Trace, Skip, SkipLast, SkipAfter, Trace, Skip, SkipLast, SkipAfter];
        assert_eq!(
            run_dispatch(&two, &[true, false], (false, false)),
            [Run(true), Skipped, Skipped, Skipped, Run(false), Run(false), Run(false), Run(false)]
        );
    }

    #[test]
    fn packed_sentinel_disables_post_pass_skipping_while_keeping_c0782359_raw() {
        use Action::Run;
        use Part::{Last, Packed, Skip, SkipAfter, SkipLast, Trace};
        // Packed trace starts the chain: helpers and 16a299aa run; c0782359 still uses raw PSO.
        let packed = [Packed, Skip, Skip, Skip, Skip, Skip, Last, SkipAfter];
        assert_eq!(run_dispatch(&packed, &[true], (true, true)), [Run(true); 8]);
        assert_eq!(run_dispatch(&packed, &[false], (true, true)), [Run(false); 8]);

        // Packed trace after an unpacked trace in the same chain: disables skip_post without re-asking.
        let mixed = [Trace, Packed, Skip, SkipLast, Last, SkipAfter];
        assert_eq!(run_dispatch(&mixed, &[true], (false, false)), [Run(true); 6]);
    }

    #[test]
    fn split_list_post_passes_follow_last_chain_state() {
        use Action::{Run, Skipped};
        use Part::{First, Last, Skip, SkipAfter, SkipLast, Trace};
        // Raw unpacked from previous list -> Skip/SkipLast/SkipAfter skipped, First/Last run raw.
        assert_eq!(run_dispatch(&[Skip, First, Last], &[], (true, true)), [Skipped, Run(true), Run(true)]);
        assert_eq!(run_dispatch(&[SkipLast, SkipAfter], &[], (true, true)), [Skipped; 2]);
        assert_eq!(run_dispatch(&[SkipAfter], &[], (true, true)), [Skipped]);
        assert_eq!(
            run_dispatch(&[First, Last, Trace, First, Last], &[false], (true, true)),
            [Run(true), Run(true), Run(false), Run(false), Run(false)]
        );

        // Non-raw from previous list -> run normally.
        assert_eq!(run_dispatch(&[Skip, First, Last], &[], (false, false)), [Run(false); 3]);
        assert_eq!(run_dispatch(&[SkipLast, SkipAfter], &[], (false, false)), [Run(false); 2]);
        assert_eq!(run_dispatch(&[SkipAfter], &[], (false, false)), [Run(false)]);

        // Raw packed from previous list -> do not skip helpers, keep Last raw.
        assert_eq!(run_dispatch(&[Skip, Last, SkipAfter], &[], (true, false)), [Run(true); 3]);
    }

    #[test]
    fn both_groups_raw_skip_ten_passes_a_frame_and_thin_two() {
        use Part::{First, Last, Skip, SkipAfter, SkipLast, Trace};
        let sun = [Trace, Skip, Skip, Skip, First, Last];
        let lamps = [Trace, Skip, Skip, Skip, Skip, Skip, SkipLast, SkipAfter];
        let went = |parts: &[Part]| run_dispatch(parts, &[true], (false, false));
        let count = |parts: &[Part], what: Action| went(parts).iter().filter(|&&a| a == what).count();
        assert_eq!(count(&sun, Action::Skipped) + count(&lamps, Action::Skipped), 10);
        assert_eq!(went(&sun)[4..], [Action::Run(true), Action::Run(true)]);
    }

    #[test]
    fn the_setting_names_the_groups() {
        assert_eq!([None, Some(0.0), Some(1.0), Some(2.0)].map(Mode::of), [Mode::Off, Mode::Off, Mode::Sun, Mode::All]);
        let covered = |mode: Mode| Group::ALL.map(|group| mode.covers(group));
        assert_eq!([Mode::Off, Mode::Sun, Mode::All].map(covered), [[false, false], [true, false], [true, true]]);
        assert_eq!([Mode::Off, Mode::Sun, Mode::All].map(|mode| Mode::held(&AtomicU8::new(mode as u8))), [Mode::Off, Mode::Sun, Mode::All]);
        assert_eq!(Group::ALL.map(|group| group.hashes().count()), [5, 6]);
        assert!(is(0xffd9_788b_a9fe_c033) && is(0x07c9_3bfb_77fe_cebb) && !is(0xf0c9_1b4d_2578_f5bf));
    }

    /// In a run without them nothing is prepared, and no dispatch is anything but the engine's.
    #[test]
    fn off_they_are_nowhere() {
        assert!(!are_on() && wanted().is_empty());
    }

    #[test]
    fn they_wait_for_a_picture_by_ray_reconstruction_and_fresh_surfaces() {
        // It made the frame before, and the surfaces are this frame's.
        assert!(goes_on(100, 99, Some(100)));
        // Nothing yet, or DLSS made the last one alone.
        assert!(!goes_on(100, 0, Some(100)) && !goes_on(100, 0, None));
        // Another upscaler took over without a word.
        assert!(goes_on(100, 98, Some(100)) && !goes_on(100, 97, Some(100)));
        assert!(goes_on(100, 99, Some(96)) && !goes_on(100, 99, Some(95)) && !goes_on(100, 99, None));
        // Noted by another thread after `now` was read.
        assert!(goes_on(100, 101, Some(101)));
    }

    /// Path tracing makes the sun's shadows itself, and nothing for the lamps.
    #[test]
    fn the_suns_step_aside_for_path_tracing() {
        let goes = |makes, traced| Group::ALL.map(|group| raw(group, makes, traced, || true));
        assert_eq!(goes(true, false), [true, true]);
        assert_eq!(goes(true, true), [false, true]);
        assert_eq!(goes(false, false), [false, false]);
        assert!(!raw(Group::Sun, true, false, || false), "its programs are not made yet");
    }

    #[test]
    fn the_menu_says_what_becomes_of_them() {
        assert_eq!(said(Mode::Off, None, [None, None], false), "Raw shadows are off");
        assert_eq!(said(Mode::Sun, None, [None, None], false), "Raw shadows: from the next start");
        assert!(said(Mode::All, Some("their programs are not there"), [None, None], false).ends_with("not in this run: their programs are not there"));
        assert_eq!(said(Mode::All, None, [Some(true), Some(true)], false), "Raw shadows: the sun's are raw; the lamps' are raw");
        assert_eq!(said(Mode::All, None, [Some(false), Some(true)], true), "Raw shadows: the sun's are path traced; the lamps' are raw");
        assert!(said(Mode::Sun, None, [Some(false), None], false).contains("does not make the pictures"));
    }

    #[test]
    fn a_change_between_the_sun_s_two_blurs_waits_for_the_next_chain() {
        use Part::{First, Last, Trace};
        let run = Run::new();
        let at = |chains: &mut Chains, part, on| chains.next(Group::Sun, part, &run, |_| on);
        for on in [true, false] {
            let (mut one, mut other) = (Chains::default(), Chains::default());
            assert_eq!([Trace, First].map(|part| at(&mut one, part, on)), [Some(on); 2]);
            run.last.store(if on { AS_BEFORE } else { RAW }, Relaxed);
            assert_eq!(at(&mut other, Last, !on), Some(on));
            assert_eq!(run.blur.load(Relaxed), 0);
        }
    }

    #[test]
    fn the_sun_and_the_lamps_chain_apart() {
        use Part::{First, Last, Skip, SkipAfter, SkipLast, Trace};
        let (mut chains, runs, mut asked) = (Chains::default(), [Run::new(), Run::new()], Vec::new());
        let parts = [
            (Group::Sun, Trace),
            (Group::Lamps, Trace),
            (Group::Sun, Skip),
            (Group::Lamps, Skip),
            (Group::Sun, First),
            (Group::Lamps, SkipLast),
            (Group::Sun, Last),
            (Group::Lamps, SkipAfter),
        ];
        let went = parts.map(|(group, part)| {
            chains.next(group, part, &runs[group as usize], |group| {
                asked.push(group);
                group == Group::Sun
            })
        });
        assert_eq!(went, [Some(true), Some(false), None, Some(false), Some(true), Some(false), Some(true), Some(false)]);
        assert_eq!(asked, [Group::Sun, Group::Lamps]);
    }
}
