//! Performance warnings: a small card at the top of the output (`painted/warning.rs`) when
//! something outside the game's own settings holds it back, saying what happens, with the
//! figures, and what to change, and a line in the log with the numbers:
//! - the card's memory past its budget while the frames are slow and the streaming has thinned
//!   all it can (the layer holds the use at its target near the budget on purpose: that is no
//!   warning), or the budget the system gives the game cut while it plays and the use near the
//!   cut budget (another program took the card's memory); at most one of each a session on a card
//!   of 8 GB or less;
//! - the PC's memory near full, Windows paging it back from the disk, or the commit nearly spent;
//! - the processor holding the frame rate back (a recording thread or the whole process near
//!   100 % while the card waits), told apart from the card holding it back;
//! - the card holding it back at a low frame rate (only then: a card at 100 % is the usual case);
//! - the drive of the shader cache nearly full.
//!
//! Each has a condition that must hold for some seconds before its card shows, a lower mark under
//! which it ends (hysteresis), and a least time before its card shows again ([`Rule`], [`Gate`]).
//! Nothing is judged out of play: before the world, on a loading screen (after a death or a fast
//! travel), in a menu or a cut scene (the title's in-game tick, `crate::dlss::played_for_ms`), or
//! with the game's window not in front; a condition's count begins anew then. One card shows at a
//! time, for [`SHOWN_FOR`] of play; Shift+F9 or a click on it closes it
//! ([`dismiss`], [`click`]). Off with `CLANCY_PERF_WARNINGS=0` or the settings menu's row
//! ([`set_on`]).
//!
//! **Cost.** A thread of its own looks once a second ([`EVERY`]): the system's figures of the
//! card's memory, of the PC's memory and of the page file, one performance counter (pages read
//! back), the process's and the recording threads' processor times, and every half minute the
//! cache's drive. The present only stores the frame line's two figures of each second
//! ([`second`]); a recording thread notes itself once ([`note_recording_thread`]). Nothing runs
//! while the warnings are off but a look at the switch each second, and, while something outside
//! the layer waits on the memory pressure (`crate::lowram::on_memory_pressure`), the look at the
//! PC's memory and its paging.
//!
//! **The memory pressure.** Each look's free memory and paging go to `crate::lowram`
//! (`note_ram`), whose physical memory level is stepped from this warning's own marks, a step
//! ahead of them, and its hooks are told of a change from this thread. Nothing goes back: the
//! warning reads none of that level.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// How often the thread looks.
pub(crate) const EVERY: Duration = Duration::from_secs(1);
/// How long a card shows.
pub(crate) const SHOWN_FOR: Duration = Duration::from_secs(12);
/// Between one card going and the next showing.
const BETWEEN_CARDS: Duration = Duration::from_secs(3);
/// After the world's load, how long nothing is judged where the title's in-game tick is not
/// hooked: the first seconds load and settle.
const SETTLE: Duration = Duration::from_secs(30);
/// How long the title must have been in play without a break (a loading screen, a menu) before
/// anything is judged.
const PLAY_SETTLE_MS: u64 = 20_000;
/// The frame rate under which the card's memory past its budget is a warning: past the budget the
/// card reads the rest over the bus, and players' logs show it as frames under this.
const VRAM_SLOW_FPS: f32 = 30.0;
/// A card with less of its own memory than this (or a launch's budget under it) is an 8 GB one:
/// one card of each memory warning a session.
const SMALL_CARD: u64 = 9000 << 20;
/// How often the cache's drive is looked at.
const DISK_EVERY: Duration = Duration::from_secs(30);

const GIB: f64 = (1u64 << 30) as f64;
const MIB: u64 = 1 << 20;

/// What a warning is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    VramFull = 0,
    VramCut,
    Ram,
    Cpu,
    Gpu,
    Disk,
}

/// Every kind, in the order a card goes first when two come in the same second.
pub(crate) const KINDS: [Kind; 6] = [Kind::VramFull, Kind::VramCut, Kind::Ram, Kind::Cpu, Kind::Gpu, Kind::Disk];

impl Kind {
    /// Its name in the log and its messages' keys (`warnings.<name>.*`).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::VramFull => "vram_full",
            Kind::VramCut => "vram_cut",
            Kind::Ram => "ram",
            Kind::Cpu => "cpu",
            Kind::Gpu => "gpu",
            Kind::Disk => "disk",
        }
    }

    /// How long its condition must hold, how long its end must hold, and the least time between
    /// two of its cards, in seconds.
    pub(crate) fn rule(self) -> Rule {
        match self {
            Kind::VramFull => Rule { hold: 30.0, end: 20.0, again: 600.0 },
            Kind::VramCut => Rule { hold: 10.0, end: 30.0, again: 900.0 },
            Kind::Ram => Rule { hold: 10.0, end: 20.0, again: 600.0 },
            Kind::Cpu => Rule { hold: 15.0, end: 20.0, again: 900.0 },
            Kind::Gpu => Rule { hold: 30.0, end: 20.0, again: 1200.0 },
            Kind::Disk => Rule { hold: 10.0, end: 60.0, again: 1800.0 },
        }
    }
}

/// The card's memory as the system counts it for the game, in bytes: in use, the budget the
/// layer goes by (the system's, or the launch's where lower), the system's own budget and the
/// highest it gave while the game was in play, and the PC's memory shared with the card in use;
/// whether it is an 8 GB card or smaller ([`SMALL_CARD`]), and the streaming pressure's level
/// (`crate::cardmem`; none where it does not thin textures on this card).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Vram {
    pub used: u64,
    pub budget: u64,
    pub system: u64,
    pub peak: u64,
    pub shared: u64,
    pub small: bool,
    pub pressure: Option<u32>,
}

/// The PC's memory, in bytes: free and in all, the commit left (with what the page files can
/// still grow by), and the pages Windows read back from the disk, in MB a second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Ram {
    pub free: u64,
    pub total: u64,
    pub commit_left: u64,
    pub paging_mb_s: Option<f32>,
}

/// The processor in the last second, in percent: the game's share of all the logical processors,
/// and its busiest recording thread's share of one.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Cpu {
    pub process: f32,
    pub busiest: Option<f32>,
}

/// One second's look. A figure the system did not give, or not asked, is `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Sample {
    /// The title in play: its in-game tick running for [`PLAY_SETTLE_MS`] without a break (no
    /// loading screen, menu or cut scene), after the world's load; where the tick is not hooked,
    /// [`SETTLE`] after the world's load.
    pub in_world: bool,
    /// The game's window has the focus and frames come.
    pub playing: bool,
    /// An upscaler is on in the settings menu (its mode sets the render size; else the title's
    /// render scale does).
    pub upscaler: bool,
    /// The frame-rate cap the frame clock runs at (frames a second).
    pub cap_fps: Option<f32>,
    /// Pipelines are being made: the processor is busy with them, not with the frame.
    pub compiling: bool,
    pub vram: Option<Vram>,
    pub ram: Option<Ram>,
    pub cpu: Option<Cpu>,
    /// The card's busy share of the last second, in percent, and the title's frame rate.
    pub card_busy: Option<f32>,
    pub fps: Option<f32>,
    /// The cache's drive: its free bytes and its name (`C:`).
    pub disk: Option<(u64, [u8; 2])>,
}

/// What a second's look says of a condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Judged {
    /// Past the mark at which the warning starts.
    Over,
    /// Between the two marks: neither starts nor ends it, and a start's count begins anew.
    Between,
    /// Under the mark at which it ends.
    Clear,
    /// Not known this second: nothing counts.
    Unknown,
}

/// Whether the frame rate `fps` is at the cap `cap` (none known: not at it): the frames are
/// held by the cap, neither by the processor nor by the card.
fn at_cap(fps: f32, cap: Option<f32>) -> bool {
    cap.is_some_and(|cap| cap > 0.0 && fps >= cap * 0.95)
}

/// The marks of `kind` for one second's look. Out of play (a loading screen, a menu, the window
/// not in front) a condition neither starts nor ends, and its count begins anew.
pub(crate) fn judge(kind: Kind, s: &Sample) -> Judged {
    use Judged::*;
    if !s.in_world || !s.playing {
        return Between;
    }
    match kind {
        Kind::VramFull => match s.vram {
            Some(v) if v.budget > 0 => {
                // The layer holds the use at its target, a thirty-second under the budget (about
                // 97 % on an 8 GB card, `crate::cardmem`): at or near the budget is its work, not
                // a warning. Past the budget the card reads the rest from the PC's memory; a
                // warning when it is far past (a tenth, at least 768 MB), the frames are slow
                // with it, and the streaming pressure (where it thins textures on this card) has
                // thinned all it can. In players' logs of 8 GB cards that is 2.4 % of the
                // sessions, every one with the frames under 25 fps past the budget for 30 s or
                // more (`warnings-200` report); 3 % past fired in 14 %.
                let target = crate::cardmem::Figures { budget: v.budget, system: v.system, used: v.used }.target();
                let past = v.used.saturating_sub(v.budget) >= (v.budget / 10).max(768 * MIB);
                let thinned = v.pressure.is_none_or(|p| p >= crate::cardmem::MOST_PRESSURE);
                // Frames held by the cap are not slow: with a cap of 30 (the default since 2.0) a
                // game at its cap reads a little under 30.
                let slow = s.fps.is_some_and(|f| f < VRAM_SLOW_FPS && !at_cap(f, s.cap_fps));
                if past && thinned && slow {
                    Over
                } else if v.used < target || s.fps.is_some_and(|f| f >= VRAM_SLOW_FPS + 5.0) {
                    Clear
                } else {
                    Between
                }
            }
            _ => Unknown,
        },
        Kind::VramCut => match s.vram {
            Some(v) if v.peak > 0 && v.system > 0 && v.budget > 0 => {
                let cut = v.peak.saturating_sub(v.system);
                // A fall of a few percent at the world's first frames is usual: 940 MB of 15.6 GB
                // on a 16 GB card (`crate::cardmem`); and a cut budget the game is far under is
                // no trouble.
                let near = v.used >= v.budget / 10 * 9;
                if cut >= (v.peak * 15 / 100).max(768 * MIB) && near {
                    Over
                } else if cut < (v.peak * 8 / 100).max(384 * MIB) || v.used < v.budget / 20 * 17 {
                    Clear
                } else {
                    Between
                }
            }
            _ => Unknown,
        },
        Kind::Ram => match s.ram {
            Some(r) if r.total > 0 => {
                // The marks are `crate::lowram`'s, whose physical memory level makes what is
                // kept for speed outside the layer give way a step before them.
                let paging = r.paging_mb_s.unwrap_or(0.0);
                let low = r.free < crate::lowram::ram_warning_low(r.total);
                let commit = r.commit_left < 2 << 30;
                let paged = paging >= crate::lowram::RAM_WARNING_PAGED_MB_S
                    && r.free < r.total * crate::lowram::RAM_WARNING_PAGED_PERCENT / 100;
                if low || commit || paged {
                    Over
                } else if r.free >= (r.total * 8 / 100).max(3 << 29) && r.commit_left >= 3 << 30 && paging < 2.0 {
                    Clear
                } else {
                    Between
                }
            }
            _ => Unknown,
        },
        Kind::Cpu => {
            if s.compiling {
                return Between;
            }
            let (Some(c), Some(busy), Some(fps)) = (s.cpu, s.card_busy, s.fps) else { return Unknown };
            let thread = c.busiest.unwrap_or(0.0);
            if at_cap(fps, s.cap_fps) {
                // At the cap chosen: nothing holds the frame rate back.
                Clear
            } else if busy < 85.0 && (thread >= 90.0 || c.process >= 90.0) {
                Over
            } else if busy >= 92.0 || (thread < 75.0 && c.process < 75.0) {
                Clear
            } else {
                Between
            }
        }
        Kind::Gpu => {
            let (Some(busy), Some(fps)) = (s.card_busy, s.fps) else { return Unknown };
            if at_cap(fps, s.cap_fps) {
                Clear
            } else if busy >= 97.0 && fps < 45.0 {
                Over
            } else if busy < 90.0 || fps >= 55.0 {
                Clear
            } else {
                Between
            }
        }
        Kind::Disk => match s.disk {
            Some((free, _)) if free < 2 << 30 => Over,
            Some((free, _)) if free >= 3 << 30 => Clear,
            Some(_) => Between,
            None => Unknown,
        },
    }
}

/// How a warning starts, ends and comes again, in seconds: its condition held for `hold`, its
/// end for `end`, and no card sooner than `again` after its last.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rule {
    pub hold: f32,
    pub end: f32,
    pub again: f32,
}

/// A warning's state: how long its condition and its end have held, whether it is on (the
/// condition held and has not ended), whether its card showed while it is on, and when its last
/// card showed (seconds since the watch began).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Gate {
    over: f32,
    clear: f32,
    on: bool,
    shown: bool,
    last: Option<f64>,
}

impl Gate {
    /// A second's look (`dt` seconds long, `now` seconds since the watch began) that judged
    /// `judged`: whether the warning's card is to show now.
    pub(crate) fn step(&mut self, rule: Rule, judged: Judged, dt: f32, now: f64) -> bool {
        match judged {
            Judged::Over => (self.over, self.clear) = (self.over + dt, 0.0),
            Judged::Between => (self.over, self.clear) = (0.0, 0.0),
            Judged::Clear => (self.over, self.clear) = (0.0, self.clear + dt),
            Judged::Unknown => {}
        }
        if !self.on && self.over >= rule.hold {
            (self.on, self.shown) = (true, false);
        }
        if self.on && self.clear >= rule.end {
            (self.on, self.over) = (false, 0.0);
        }
        // Once while on, and not sooner than `again` after the last card: a condition that
        // began before that shows when that time is up, if it still holds.
        if self.on && !self.shown && self.last.is_none_or(|t| now - t >= f64::from(rule.again)) {
            (self.shown, self.last) = (true, Some(now));
            return true;
        }
        false
    }

    /// Whether the warning is on.
    pub(crate) fn on(&self) -> bool {
        self.on
    }
}

/// Every warning's state over the run.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    gates: [Gate; KINDS.len()],
    now: f64,
}

impl Watch {
    /// A second's look `dt` seconds long: the warnings whose cards are to show now.
    pub(crate) fn step(&mut self, s: &Sample, dt: f32) -> Vec<Kind> {
        self.now += f64::from(dt);
        let small = s.vram.is_some_and(|v| v.small);
        KINDS
            .into_iter()
            .filter(|&k| {
                let mut rule = k.rule();
                // An 8 GB card runs near its memory's end: one card of each a session.
                if small && matches!(k, Kind::VramFull | Kind::VramCut) {
                    rule.again = f32::INFINITY;
                }
                self.gates[k as usize].step(rule, judge(k, s), dt, self.now)
            })
            .collect()
    }

    /// Whether `kind` is on now.
    pub(crate) fn on(&self, kind: Kind) -> bool {
        self.gates[kind as usize].on()
    }
}

// ---------------------------------------------------------------- the words

/// A number of bytes in GB with a decimal, with the language's decimal mark.
fn gb(bytes: u64) -> String {
    let s = format!("{:.1}", bytes as f64 / GIB);
    match clancy_core::i18n::lookup("warnings.decimal") {
        Some(mark) if mark != "." => s.replace('.', mark),
        _ => s,
    }
}

/// Where a row of the settings menu is: its tab's name and its own (a line of the card breaks
/// after the mark between them, not before it).
fn path(tab: &str, row: &str) -> String {
    format!("{}\u{A0}\u{203A} {}", clancy_core::i18n::text(tab), clancy_core::i18n::text(row))
}

/// What the card of `kind` says, with the figures of `s`.
pub(crate) fn words(kind: Kind, s: &Sample) -> super::painted::warning::Words {
    use clancy_core::i18n::{format, text};
    let key = |part: &str| format!("warnings.{}.{part}", kind.name());
    let vram = s.vram.unwrap_or_default();
    let ram = s.ram.unwrap_or_default();
    let texture = path("look.tab.upscaling", "setting.texture_detail.label");
    let mode = path("look.tab.upscaling", "setting.upscaler_mode.label");
    // Without an upscaler its mode does nothing (the menu shows it dimmed): the title's render
    // scale sets the render size then.
    let scale = path("look.tab.upscaling", "setting.scaling_mode.label");
    let (balanced, performance) = (text("menu.choice.balanced"), text("menu.choice.performance"));
    let what = match kind {
        Kind::VramFull => format(&key("what"), &[&gb(vram.used), &gb(vram.budget)]),
        Kind::VramCut => format(&key("what"), &[&gb(vram.system), &gb(vram.peak)]),
        Kind::Ram if ram.commit_left < 2 << 30 => format("warnings.ram.what_commit", &[&gb(ram.commit_left)]),
        Kind::Ram if ram.paging_mb_s.is_some_and(|p| p >= 8.0) && ram.free >= (ram.total / 20).max(1 << 30) => format(
            "warnings.ram.what_paging",
            &[&gb(ram.free), &gb(ram.total), &format!("{:.0}", ram.paging_mb_s.unwrap_or(0.0))],
        ),
        Kind::Ram => format(&key("what"), &[&gb(ram.free), &gb(ram.total)]),
        Kind::Cpu => {
            // A thread's text when a recording thread was full, else the whole process's.
            let c = s.cpu.unwrap_or_default();
            let busy = format!("{:.0}", s.card_busy.unwrap_or(0.0));
            match c.busiest.filter(|&b| b >= 90.0) {
                Some(thread) => format(&key("what"), &[&format!("{thread:.0}"), &busy]),
                None => format("warnings.cpu.what_process", &[&format!("{:.0}", c.process), &busy]),
            }
        }
        Kind::Gpu => format(&key("what"), &[&format!("{:.0}", s.card_busy.unwrap_or(0.0)), &format!("{:.0}", s.fps.unwrap_or(0.0))]),
        Kind::Disk => {
            let (free, drive) = s.disk.unwrap_or((0, *b"C:"));
            format(&key("what"), &[&gb(free), &String::from_utf8_lossy(&drive)])
        }
    };
    let action = match kind {
        Kind::VramFull if s.upscaler => format(&key("do"), &[&texture, &mode, &balanced, &performance]),
        Kind::VramFull => format("warnings.vram_full.do_scale", &[&texture, &scale]),
        Kind::VramCut => format(&key("do"), &[&texture]),
        Kind::Ram => text(&key("do")).to_owned(),
        Kind::Cpu => format(
            &key("do"),
            &[
                &path("look.tab.display", "setting.crowd_density.label"),
                &path("look.tab.display", "setting.traffic_density.label"),
                &path("look.tab.display", "setting.frame_rate.label"),
            ],
        ),
        Kind::Gpu if s.upscaler => format(&key("do"), &[&mode, &balanced, &performance]),
        Kind::Gpu => format("warnings.gpu.do_scale", &[&scale]),
        Kind::Disk => format(&key("do"), &[&String::from_utf8_lossy(&s.disk.map_or(*b"C:", |d| d.1))]),
    };
    // (A line breaks after "F10 ›", not before the mark.)
    let keep = |s: String| s.replace("F10 \u{203A}", "F10\u{A0}\u{203A}");
    super::painted::warning::Words {
        title: text(&key("title")).to_owned(),
        what,
        action: keep(action),
        close: keep(format("warnings.close", &[&path("look.tab.hud", "look.start.perf_warnings.label")])),
    }
}

/// The log's line for `kind`'s card, with the numbers of `s`.
pub(crate) fn log_line(kind: Kind, s: &Sample) -> String {
    let mb = |b: u64| b / MIB;
    let opt = |v: Option<f32>| v.map_or("-".to_owned(), |v| format!("{v:.0}"));
    match kind {
        Kind::VramFull | Kind::VramCut => {
            let v = s.vram.unwrap_or_default();
            format!(
                "performance warning ({}): the card's memory in use {} MB of a budget of {} MB ({:.1}%); the system's budget \
                 {} MB, its highest in play {} MB; the PC's memory shared with the card in use {} MB; streaming pressure {}; \
                 {} fps",
                kind.name(),
                mb(v.used),
                mb(v.budget),
                v.used as f64 * 100.0 / v.budget.max(1) as f64,
                mb(v.system),
                mb(v.peak),
                mb(v.shared),
                v.pressure.map_or("off".to_owned(), |p| format!("{p} of {}", crate::cardmem::MOST_PRESSURE)),
                opt(s.fps)
            )
        }
        Kind::Ram => {
            let r = s.ram.unwrap_or_default();
            format!(
                "performance warning (ram): the PC's memory free {} MB of {} MB; commit left {} MB (with the page files' \
                 growth); pages read back from the disk {} MB/s",
                mb(r.free),
                mb(r.total),
                mb(r.commit_left),
                r.paging_mb_s.map_or("-".to_owned(), |p| format!("{p:.1}"))
            )
        }
        Kind::Cpu | Kind::Gpu => {
            let c = s.cpu.unwrap_or_default();
            format!(
                "performance warning ({}): the busiest recording thread {}% of a processor, the game {}% of all of them; the \
                 card busy {}%; {} fps",
                kind.name(),
                opt(c.busiest),
                format_args!("{:.0}", c.process),
                opt(s.card_busy),
                opt(s.fps)
            )
        }
        Kind::Disk => {
            let (free, drive) = s.disk.unwrap_or((0, *b"C:"));
            format!(
                "performance warning (disk): {} MB free on {}, the shader cache's drive ({})",
                mb(free),
                String::from_utf8_lossy(&drive),
                crate::pipeline::pipeline_cache_dir().map_or("-".to_owned(), |d| d.display().to_string())
            )
        }
    }
}

// ---------------------------------------------------------------- the switch

/// Off, on, or not read yet.
static ON: AtomicU8 = AtomicU8::new(UNREAD);
const UNREAD: u8 = 2;

/// Whether `CLANCY_PERF_WARNINGS` (`value`) leaves the warnings on: on unless `0`, `off`,
/// `false` or `no`.
fn on_from(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether the warnings are on (`CLANCY_PERF_WARNINGS`, or the menu's row since).
pub fn on() -> bool {
    match ON.load(Relaxed) {
        UNREAD => {
            let on = on_from(std::env::var("CLANCY_PERF_WARNINGS").ok().as_deref());
            let _ = ON.compare_exchange(UNREAD, u8::from(on), Relaxed, Relaxed);
            ON.load(Relaxed) == 1
        }
        v => v == 1,
    }
}

/// The settings menu's row turned the warnings on or off, from now on.
pub fn set_on(on: bool) {
    ON.store(u8::from(on), Relaxed);
    if !on {
        dismiss();
    }
}

// ---------------------------------------------------------------- from the frame

/// The frame line's figures of its last second, as f32 bits (NaN: not known): the card's busy
/// share in percent and the title's frame rate.
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);
static FPS: AtomicU32 = AtomicU32::new(u32::MAX);
/// When the frame line last gave them, in [`crate::host::now_ms`].
static SECOND_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The frame line's second (on the present): the card's busy share and the frame rate. Two
/// stores; the first starts the warnings' thread.
pub(crate) fn second(fps: f64, busy: Option<f64>) {
    BUSY.store((busy.unwrap_or(f64::NAN) as f32).to_bits(), Relaxed);
    FPS.store((fps as f32).to_bits(), Relaxed);
    SECOND_AT.store(crate::host::now_ms().max(1), Relaxed);
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("clancy-warnings".into()).spawn(run) {
            tracing::warn!("performance warnings: no thread of their own ({e}); none will show");
        }
    });
}

fn known(bits: &AtomicU32) -> Option<f32> {
    Some(f32::from_bits(bits.load(Relaxed))).filter(|v| v.is_finite())
}

/// The recording threads' ids, as each first noted itself (at most [`RECORDERS_MOST`]).
static RECORDERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
const RECORDERS_MOST: usize = 64;

/// A thread that records the title's lists, or translates them: noted once, for the busiest
/// thread's load. A thread-local flag at later calls.
pub(crate) fn note_recording_thread() {
    thread_local! {
        static NOTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if NOTED.with(|n| n.replace(true)) {
        return;
    }
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let mut all = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
    if all.len() < RECORDERS_MOST && !all.contains(&id) {
        all.push(id);
    }
}

// ---------------------------------------------------------------- the card

/// The card showing: its warning, how long it has shown with the game in play and in front, and
/// whether it is on the screen now (it is taken off while the game's window is not in front).
struct Showing {
    kind: Kind,
    shown_for: f32,
    visible: bool,
}

/// The card shown, the cards waiting, when the last went, and the count of cards taken away
/// (a card painted while one was taken away is not shown).
struct Cards {
    showing: Option<Showing>,
    waiting: VecDeque<Kind>,
    gone_at: Option<Instant>,
    taken: u64,
}

static CARDS: Mutex<Cards> = Mutex::new(Cards { showing: None, waiting: VecDeque::new(), gone_at: None, taken: 0 });
/// The card's output changed: painted again at the next look.
static STALE: AtomicBool = AtomicBool::new(false);

/// Closes the card showing (Shift+F9, a click, or the menu's row turned off); whether one
/// showed. The cards' lock is never held over a painting: this costs a lock and a flag.
pub fn dismiss() -> bool {
    let mut cards = CARDS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(showing) = cards.showing.take() else { return false };
    cards.gone_at = Some(Instant::now());
    cards.taken += 1;
    super::hide_warning();
    drop(cards);
    tracing::info!("performance warning ({}) closed", showing.kind.name());
    true
}

/// A click at `client` of a window whose client area is `client_size` (the swap chain's picture
/// stretched over it): on the card showing, it closes it (and nothing else is to see the click).
pub fn click(client: (i32, i32), client_size: (u32, u32)) -> bool {
    let Some(p) = super::warning_placed() else { return false };
    hits(client, client_size, p) && dismiss()
}

/// Whether `client` of a client area `(cw, ch)` large falls on the picture put as `p` says.
fn hits(client: (i32, i32), (cw, ch): (u32, u32), p: super::Placed) -> bool {
    let (ow, oh) = p.output;
    let x = client.0 as f32 * ow as f32 / cw.max(1) as f32;
    let y = client.1 as f32 * oh as f32 / ch.max(1) as f32;
    x >= p.at.0 as f32 && y >= p.at.1 as f32 && x < (p.at.0 + p.size.0) as f32 && y < (p.at.1 + p.size.1) as f32
}

/// What a look does with the cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Nothing,
    /// The card showing painted again (a new output, or back in front).
    Again(Kind),
    /// A waiting card shown.
    Show(Kind),
}

/// After a look `dt` seconds long: the card shown goes after [`SHOWN_FOR`] of play, is taken off
/// the screen while the game's window is not in front (and put back after), or is painted again
/// for a new output; the next waiting shows (if its warning is still on) once [`BETWEEN_CARDS`]
/// passed, and only in play. Painted outside the cards' lock.
fn cards_after(watch: &Watch, fired: &[Kind], s: &Sample, dt: f32) {
    let (next, taken) = {
        let mut cards = CARDS.lock().unwrap_or_else(|e| e.into_inner());
        for &k in fired {
            if !cards.waiting.contains(&k) && cards.showing.as_ref().is_none_or(|c| c.kind != k) {
                cards.waiting.push_back(k);
            }
        }
        let recent = cards.gone_at.is_some_and(|t| t.elapsed() < BETWEEN_CARDS);
        let next = match cards.showing.as_mut() {
            Some(showing) => {
                if s.playing {
                    showing.shown_for += dt;
                }
                if showing.shown_for >= SHOWN_FOR.as_secs_f32() {
                    cards.showing = None;
                    cards.gone_at = Some(Instant::now());
                    cards.taken += 1;
                    super::hide_warning();
                    Next::Nothing
                } else if !s.playing {
                    if showing.visible {
                        showing.visible = false;
                        super::hide_warning();
                    }
                    Next::Nothing
                } else if !showing.visible || STALE.swap(false, Relaxed) {
                    Next::Again(showing.kind)
                } else {
                    Next::Nothing
                }
            }
            None if !(s.in_world && s.playing) || recent => Next::Nothing,
            None => {
                let mut next = Next::Nothing;
                while let Some(k) = cards.waiting.pop_front() {
                    if watch.on(k) {
                        next = Next::Show(k);
                        break;
                    }
                }
                next
            }
        };
        (next, cards.taken)
    };
    let kind = match next {
        Next::Nothing => return,
        Next::Again(kind) | Next::Show(kind) => kind,
    };
    let ready = super::painted::warning::ready(&words(kind, s), Box::new(|| STALE.store(true, Relaxed)));
    let mut cards = CARDS.lock().unwrap_or_else(|e| e.into_inner());
    // Not if the card was taken away (or went) while it was painted.
    if cards.taken != taken {
        return;
    }
    match (next, cards.showing.as_mut()) {
        (Next::Show(_), None) => cards.showing = Some(Showing { kind, shown_for: 0.0, visible: true }),
        (Next::Again(_), Some(showing)) if showing.kind == kind => showing.visible = true,
        _ => return,
    }
    super::show_ready_warning(ready);
}

// ---------------------------------------------------------------- the looks

/// What the thread keeps between looks.
struct Looks {
    process: Option<(Instant, u64)>,
    threads: Vec<(u32, windows_sys::Win32::Foundation::HANDLE, u64)>,
    threads_at: Option<Instant>,
    paging: Option<Paging>,
    paging_tried: bool,
    peak: u64,
    disk: Option<(Instant, Option<(u64, [u8; 2])>)>,
    world_at: Option<Instant>,
}

// SAFETY: the thread handles are used by the warnings' thread alone.
unsafe impl Send for Looks {}

impl Looks {
    fn new() -> Looks {
        Looks { process: None, threads: Vec::new(), threads_at: None, paging: None, paging_tried: false, peak: 0, disk: None, world_at: None }
    }

    /// This second's look.
    fn look(&mut self) -> Sample {
        let world = crate::pipeline::world_phases_built();
        if world {
            self.world_at.get_or_insert_with(Instant::now);
        }
        let in_world = world && in_play(crate::dlss::played_for_ms(), self.world_at.map(|t| t.elapsed()));
        // Frames came in the last two seconds, to a window of ours with the focus.
        let fresh = crate::host::now_ms().saturating_sub(SECOND_AT.load(Relaxed)) <= 2500;
        let playing = fresh && foreground();
        let [_, _, making, waiting] = crate::pipeline::host_counts();
        Sample {
            in_world,
            playing,
            upscaler: crate::dlss::on(),
            cap_fps: Some(crate::frame::cap_fps()).filter(|c| c.is_finite() && *c > 0.0),
            compiling: making + waiting > 0,
            vram: self.vram(in_world && playing),
            ram: self.ram(),
            cpu: self.cpu(),
            card_busy: known(&BUSY),
            fps: known(&FPS),
            disk: self.disk(),
        }
    }

    /// The card's memory; the highest budget is taken only `in_play` (in the world, in front):
    /// the system's budget before the world and with the game behind other windows is not the
    /// game's to lose.
    fn vram(&mut self, in_play: bool) -> Option<Vram> {
        let host = crate::host::host_if_initialized()?;
        let [own, shared] = host.video_memory_groups()?;
        if in_play {
            self.peak = self.peak.max(own[0]);
        }
        let asked = crate::cardmem::asked();
        let budget = if asked > 0 { own[0].min(asked) } else { own[0] };
        let memory = match host.adapter_memory() {
            0 => asked,
            m if asked > 0 => m.min(asked),
            m => m,
        };
        Some(Vram {
            used: own[1],
            budget,
            system: own[0],
            peak: self.peak,
            shared: shared[1],
            small: memory != 0 && memory < SMALL_CARD,
            pressure: crate::cardmem::pressure_thins().then(crate::cardmem::pressure_level),
        })
    }

    fn ram(&mut self) -> Option<Ram> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: a sized, writable structure.
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 || m.ullTotalPhys == 0 {
            return None;
        }
        let growth = crate::pagefile::growth(m.ullTotalPhys, m.ullTotalPageFile);
        if !self.paging_tried {
            self.paging_tried = true;
            self.paging = Paging::new();
        }
        Some(Ram {
            free: m.ullAvailPhys,
            total: m.ullTotalPhys,
            commit_left: m.ullAvailPageFile.saturating_add(growth),
            paging_mb_s: self.paging.as_ref().and_then(Paging::read),
        })
    }

    fn cpu(&mut self) -> Option<Cpu> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes};
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut t = [zero; 4];
        // SAFETY: our own process; four writable FILETIMEs.
        if unsafe { GetProcessTimes(GetCurrentProcess(), &mut t[0], &mut t[1], &mut t[2], &mut t[3]) } == 0 {
            return None;
        }
        let now = Instant::now();
        let busy = ticks(t[2]) + ticks(t[3]);
        let (then, before) = self.process.replace((now, busy))?;
        let wall = now.duration_since(then).as_nanos() as f64 / 100.0;
        // SAFETY: a plain query.
        let processors = f64::from(unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1));
        let process = (busy.saturating_sub(before) as f64 / (wall * processors).max(1.0) * 100.0).clamp(0.0, 100.0) as f32;
        Some(Cpu { process, busiest: self.busiest(now) })
    }

    /// The busiest recording thread's share of a processor since the last look.
    fn busiest(&mut self, now: Instant) -> Option<f32> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
        let ids: Vec<u32> = RECORDERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let new: Vec<u32> = ids.into_iter().filter(|id| !self.threads.iter().any(|t| t.0 == *id)).collect();
        for id in new {
            // SAFETY: a thread of this process, asked for its times only; kept open for the run
            // (its id is not given to another thread while it is).
            let h = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) };
            if !h.is_null() {
                self.threads.push((id, h, u64::MAX));
            }
        }
        let then = self.threads_at.replace(now);
        let wall = then.map_or(0.0, |t| now.duration_since(t).as_nanos() as f64 / 100.0);
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut most: Option<f32> = None;
        for (_, h, last) in &mut self.threads {
            let mut t = [zero; 4];
            // SAFETY: an open handle with the right to ask; four writable FILETIMEs.
            if unsafe { GetThreadTimes(*h, &mut t[0], &mut t[1], &mut t[2], &mut t[3]) } == 0 {
                continue;
            }
            let busy = (u64::from(t[2].dwHighDateTime) << 32 | u64::from(t[2].dwLowDateTime))
                + (u64::from(t[3].dwHighDateTime) << 32 | u64::from(t[3].dwLowDateTime));
            let before = std::mem::replace(last, busy);
            if before != u64::MAX && wall > 0.0 {
                let share = (busy.saturating_sub(before) as f64 / wall * 100.0).clamp(0.0, 100.0) as f32;
                most = Some(most.map_or(share, |m| m.max(share)));
            }
        }
        most
    }

    /// The cache's drive, looked at every [`DISK_EVERY`].
    fn disk(&mut self) -> Option<(u64, [u8; 2])> {
        if let Some((at, d)) = self.disk
            && at.elapsed() < DISK_EVERY
        {
            return d;
        }
        let d = crate::pipeline::pipeline_cache_dir().and_then(|dir| drive_free(dir));
        self.disk = Some((Instant::now(), d));
        d
    }
}

/// Whether the title is in play: its in-game tick running for [`PLAY_SETTLE_MS`] without a break
/// (`played`, ms; `None` where the tick is not hooked), else [`SETTLE`] since the world's load
/// (`since_world`).
fn in_play(played: Option<u64>, since_world: Option<Duration>) -> bool {
    match played {
        Some(ms) => ms >= PLAY_SETTLE_MS,
        None => since_world.is_some_and(|t| t >= SETTLE),
    }
}

/// The free bytes of the drive `dir` is on, and its name (`C:`).
fn drive_free(dir: &std::path::Path) -> Option<(u64, [u8; 2])> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let (mut free, mut size) = (0u64, 0u64);
    // SAFETY: a terminated path and live outputs.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut size, std::ptr::null_mut()) } != 0;
    let letter = dir.to_string_lossy().chars().next().filter(char::is_ascii_alphabetic).map_or(b'?', |c| c.to_ascii_uppercase() as u8);
    ok.then_some((free, [letter, b':']))
}

/// Whether the foreground window is one of this process's.
fn foreground() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    // SAFETY: plain queries of the foreground window.
    unsafe {
        let window = GetForegroundWindow();
        !window.is_invalid() && GetWindowThreadProcessId(window, Some(&mut pid)) != 0 && pid == std::process::id()
    }
}

/// The pages Windows reads back from the disk (`\Memory\Pages Input/sec`), a performance counter
/// of its own query.
struct Paging {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
}

impl Paging {
    fn new() -> Option<Paging> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW};
        let mut query = std::ptr::null_mut();
        // SAFETY: a query of our own on this machine.
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
            return None;
        }
        let path: Vec<u16> = r"\Memory\Pages Input/sec".encode_utf16().chain(Some(0)).collect();
        let mut counter = std::ptr::null_mut();
        // SAFETY: an open query, a terminated path.
        if unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) } != 0 {
            // SAFETY: our open query, closed once.
            unsafe { PdhCloseQuery(query) };
            return None;
        }
        // SAFETY: an open query; the first collection is the rate's start.
        unsafe { PdhCollectQueryData(query) };
        Some(Paging { query, counter })
    }

    /// MB a second read back since the last reading.
    fn read(&self) -> Option<f32> {
        use windows_sys::Win32::System::Performance::{PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhCollectQueryData, PdhGetFormattedCounterValue};
        // SAFETY: an open query.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: a counter of the open, collected query; a writable value.
        if unsafe { PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut v) } != 0 || v.CStatus != 0 {
            return None;
        }
        // SAFETY: asked as a double (any bits are a double).
        let pages = unsafe { v.Anonymous.doubleValue };
        Some((pages * 4096.0 / MIB as f64) as f32)
    }
}

// SAFETY: used by the warnings' thread alone.
unsafe impl Send for Paging {}

/// The warnings' thread: a look each second while they are on, the cards after it.
fn run() {
    let mut looks = Looks::new();
    let mut watch = Watch::default();
    let mut last = Instant::now();
    // The looks' cost: their count and their sum, said once after a minute.
    let (mut count, mut spent, mut said) = (0u32, Duration::ZERO, false);
    loop {
        std::thread::sleep(EVERY);
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32().min(5.0);
        last = now;
        if !on() {
            // The physical memory for `crate::lowram`'s level, while something outside the
            // layer waits on it: the memory and the paging only.
            if crate::lowram::ram_wanted() {
                if let Some(r) = looks.ram() {
                    crate::lowram::note_ram(r.free, r.total, r.paging_mb_s);
                }
                crate::lowram::tell();
            }
            continue;
        }
        let s = looks.look();
        if let Some(r) = s.ram {
            crate::lowram::note_ram(r.free, r.total, r.paging_mb_s);
        }
        crate::lowram::tell();
        let fired = watch.step(&s, dt);
        for &k in &fired {
            tracing::warn!("{}", log_line(k, &s));
        }
        cards_after(&watch, &fired, &s, dt);
        count += 1;
        spent += now.elapsed();
        if !said && count == 60 {
            said = true;
            tracing::info!(
                "performance warnings: on (CLANCY_PERF_WARNINGS); a look costs {:.0} us on their own thread (mean of 60, \
                 {} recording threads watched)",
                spent.as_secs_f64() * 1e6 / 60.0,
                looks.threads.len()
            );
        }
    }
}

/// For pictures to look at without the game: each warning with figures like a game's, the PC's
/// memory with its three texts.
#[cfg(test)]
pub(crate) fn preview_cards() -> Vec<(&'static str, Kind, Sample)> {
    const GB: u64 = 1 << 30;
    let v = Vram { used: 8300 * MIB, budget: 7900 * MIB, system: 6200 * MIB, peak: 7900 * MIB, shared: 900 * MIB, small: false, pressure: Some(4) };
    let r = Ram { free: 900 * MIB, total: 16 * GB, commit_left: 6 * GB, paging_mb_s: Some(30.0) };
    let s = Sample {
        in_world: true,
        playing: true,
        upscaler: true,
        vram: Some(v),
        ram: Some(r),
        cpu: Some(Cpu { process: 45.0, busiest: Some(98.0) }),
        card_busy: Some(62.0),
        fps: Some(41.0),
        disk: Some((1500 * MIB, *b"D:")),
        ..Default::default()
    };
    let gpu = Sample { card_busy: Some(99.0), fps: Some(38.0), ..s };
    vec![
        ("vram-full", Kind::VramFull, s),
        ("vram-full-no-upscaler", Kind::VramFull, Sample { upscaler: false, ..s }),
        ("vram-cut", Kind::VramCut, s),
        ("ram", Kind::Ram, s),
        ("ram-paging", Kind::Ram, Sample { ram: Some(Ram { free: 1500 * MIB, ..r }), ..s }),
        ("ram-commit", Kind::Ram, Sample { ram: Some(Ram { commit_left: GB, ..r }), ..s }),
        ("cpu", Kind::Cpu, s),
        ("cpu-process", Kind::Cpu, Sample { cpu: Some(Cpu { process: 93.0, busiest: Some(61.0) }), ..s }),
        ("gpu", Kind::Gpu, gpu),
        ("gpu-no-upscaler", Kind::Gpu, Sample { upscaler: false, ..gpu }),
        ("disk", Kind::Disk, s),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn world() -> Sample {
        Sample { in_world: true, playing: true, ..Default::default() }
    }

    /// The card's memory `used_mb` of `budget_mb` on a large card, at 25 fps, the streaming
    /// pressure at its most.
    fn vram(used_mb: u64, budget_mb: u64) -> Sample {
        let v = Vram {
            used: used_mb * MIB,
            budget: budget_mb * MIB,
            system: budget_mb * MIB,
            peak: budget_mb * MIB,
            shared: 0,
            small: false,
            pressure: Some(crate::cardmem::MOST_PRESSURE),
        };
        Sample { vram: Some(v), fps: Some(25.0), ..world() }
    }

    /// Runs `samples` one second apart through a fresh watch: the seconds (from 1) at which
    /// `kind`'s card was to show.
    fn shows(kind: Kind, samples: impl IntoIterator<Item = Sample>) -> Vec<u32> {
        let mut w = Watch::default();
        samples.into_iter().enumerate().filter(|(_, s)| w.step(s, 1.0).contains(&kind)).map(|(i, _)| i as u32 + 1).collect()
    }

    // A budget of 7900 MB: the layer's target 7653 MB; a tenth past the budget from 8690.

    #[test]
    fn the_card_shows_after_the_condition_held_its_seconds() {
        // 29 s past the budget is not enough; the 30th second shows it, once.
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(vram(8800, 7900), 29)), Vec::<u32>::new());
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(vram(8800, 7900), 120)), vec![30]);
        // A second under the mark starts the count again.
        let broken = (0..60).map(|i| if i == 6 { vram(7800, 7900) } else { vram(8800, 7900) });
        assert_eq!(shows(Kind::VramFull, broken), vec![37]);
    }

    /// With the default cap of 30 a game at its cap reads a little under 30: that is no slow
    /// frame rate, so the card's memory past its budget shows nothing then; below the cap it does.
    #[test]
    fn at_a_cap_of_30_the_frames_are_not_slow() {
        let at = |fps: f32, cap: Option<f32>| Sample { fps: Some(fps), cap_fps: cap, ..vram(8800, 7900) };
        let shown = |s: Sample| shows(Kind::VramFull, std::iter::repeat_n(s, 120));
        // 29.8 fps with the cap at 30: held by the cap.
        assert_eq!(shown(at(29.8, Some(30.0))), Vec::<u32>::new());
        // 25 fps under a cap of 30, or 29.8 with no cap known: slow, as before.
        assert_eq!(shown(at(25.0, Some(30.0))), vec![30]);
        assert_eq!(shown(at(29.8, None)), vec![30]);
        // A cap of 60 does not hold a game at 29.8.
        assert_eq!(shown(at(29.8, Some(60.0))), vec![30]);
    }

    #[test]
    fn between_the_marks_neither_starts_nor_ends_it() {
        // Between the target and past the budget: no start.
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(vram(7800, 7900), 120)), Vec::<u32>::new());
        // On past the budget, then between for a long while: it stays on, no second card; under
        // the target for 20 s ends it, and on again after the least time shows it again.
        let mut w = Watch::default();
        let mut shown = Vec::new();
        let mut at = 0;
        let mut run = |w: &mut Watch, s: Sample, n: u32, shown: &mut Vec<u32>| {
            for _ in 0..n {
                at += 1;
                if w.step(&s, 1.0).contains(&Kind::VramFull) {
                    shown.push(at);
                }
            }
        };
        run(&mut w, vram(8800, 7900), 30, &mut shown);
        run(&mut w, vram(7800, 7900), 300, &mut shown);
        assert!(w.on(Kind::VramFull));
        run(&mut w, vram(7500, 7900), 19, &mut shown);
        assert!(w.on(Kind::VramFull));
        run(&mut w, vram(7500, 7900), 1, &mut shown);
        assert!(!w.on(Kind::VramFull));
        // At 350 s: on again, but the least time (600 s since the card at 30 s) is not up.
        run(&mut w, vram(8800, 7900), 100, &mut shown);
        assert!(w.on(Kind::VramFull));
        assert_eq!(shown, vec![30]);
        // Still on when the least time is up: the card shows then.
        run(&mut w, vram(8800, 7900), 200, &mut shown);
        assert_eq!(shown, vec![30, 630]);
    }

    /// The layer's own work is no warning: an 8 GB card held at its target (97 % of the budget,
    /// players' logs) or at the budget, however long, shows nothing; past it, only with slow
    /// frames and the streaming thinned all it can; and one card a session there.
    #[test]
    fn an_8_gb_card_at_its_target_shows_nothing_and_past_it_one_card() {
        let small = |used: u64, fps: f32, pressure: u32| {
            let mut s = vram(used, 7378);
            s.fps = Some(fps);
            s.vram = s.vram.map(|v| Vram { small: true, pressure: Some(pressure), ..v });
            s
        };
        // 7148 of 7378 MB (97 %), and at the budget, at 25 fps: an hour, nothing.
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(small(7148, 25.0, 4), 3600)), Vec::<u32>::new());
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(small(7378, 25.0, 4), 3600)), Vec::<u32>::new());
        // A little past the budget, slow and thinned: nothing (the frames that wait are few).
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(small(7800, 25.0, 4), 600)), Vec::<u32>::new());
        // Far past it with good frames, or with the streaming not at its most: nothing.
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(small(8300, 50.0, 4), 600)), Vec::<u32>::new());
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(small(8300, 25.0, 2), 600)), Vec::<u32>::new());
        // Far past it, slow, thinned: one card; again after an end and an hour: none on 8 GB.
        let episode = || std::iter::repeat_n(small(8300, 25.0, 4), 60).chain(std::iter::repeat_n(small(7000, 60.0, 0), 60));
        let hour: Vec<Sample> = (0..30).flat_map(|_| episode()).collect();
        assert_eq!(shows(Kind::VramFull, hour.clone()), vec![30]);
        // A larger card shows it again after the least time.
        let large: Vec<Sample> = hour.into_iter().map(|mut s| {
            s.vram = s.vram.map(|v| Vram { small: false, ..v });
            s
        }).collect();
        assert!(shows(Kind::VramFull, large).len() > 1);
        // Where the streaming does not thin (a larger card), past the budget and slow is enough.
        let unthinned = Sample { vram: vram(8800, 7900).vram.map(|v| Vram { pressure: None, ..v }), ..vram(8800, 7900) };
        assert_eq!(shows(Kind::VramFull, std::iter::repeat_n(unthinned, 60)), vec![30]);
    }

    #[test]
    fn the_least_time_between_cards_holds_after_an_end() {
        let mut gate = Gate::default();
        let rule = Rule { hold: 2.0, end: 2.0, again: 60.0 };
        let mut t = 0.0;
        let mut step = |gate: &mut Gate, j: Judged| {
            t += 1.0;
            gate.step(rule, j, 1.0, t)
        };
        assert!(!step(&mut gate, Judged::Over));
        assert!(step(&mut gate, Judged::Over));
        for _ in 0..2 {
            step(&mut gate, Judged::Clear);
        }
        assert!(!gate.on());
        // On again within the minute: no card until the minute is up.
        let early: Vec<bool> = (0..10).map(|_| step(&mut gate, Judged::Over)).collect();
        assert!(early.iter().all(|s| !s));
        let late: Vec<bool> = (0..60).map(|_| step(&mut gate, Judged::Over)).collect();
        assert_eq!(late.iter().filter(|s| **s).count(), 1);
    }

    #[test]
    fn an_unknown_second_neither_counts_nor_breaks() {
        let mut gate = Gate::default();
        let rule = Rule { hold: 3.0, end: 3.0, again: 0.0 };
        assert!(!gate.step(rule, Judged::Over, 1.0, 1.0));
        assert!(!gate.step(rule, Judged::Unknown, 1.0, 2.0));
        assert!(!gate.step(rule, Judged::Over, 1.0, 3.0));
        assert!(gate.step(rule, Judged::Over, 1.0, 4.0));
    }

    /// Out of play or out of focus nothing starts, and a count begins anew.
    #[test]
    fn nothing_is_judged_out_of_play_or_out_of_focus() {
        let full = Sample {
            cpu: Some(Cpu { process: 99.0, busiest: Some(99.0) }),
            card_busy: Some(20.0),
            disk: Some((GB, *b"C:")),
            ram: Some(Ram { free: 100 * MIB, total: 16 * GB, commit_left: GB, paging_mb_s: Some(50.0) }),
            // Past a budget Windows cut from 7900 to 6500 MB.
            vram: Some(Vram { used: 7300 * MIB, budget: 6500 * MIB, system: 6500 * MIB, peak: 7900 * MIB, shared: 0, small: false, pressure: None }),
            ..vram(0, 7900)
        };
        for k in KINDS {
            // (The card's own needs the card full; the processor's, the card waiting.)
            let full = if k == Kind::Gpu { Sample { card_busy: Some(99.0), ..full } } else { full };
            assert_eq!(judge(k, &Sample { in_world: false, ..full }), Judged::Between, "{k:?}");
            assert_eq!(judge(k, &Sample { playing: false, ..full }), Judged::Between, "{k:?}");
            assert_eq!(judge(k, &full), Judged::Over, "{k:?}");
        }
        // A loading screen (after a death or a fast travel) with the processor at 99 % and the
        // card at 20 % for 30 s: nothing; and a second out of front starts the counts anew.
        let loading = Sample { in_world: false, ..full };
        let mut w = Watch::default();
        assert!((0..30).all(|_| w.step(&loading, 1.0).is_empty()));
        let cpu = Sample { vram: None, ram: None, disk: None, fps: Some(40.0), ..full };
        let away = Sample { playing: false, ..cpu };
        let mut w = Watch::default();
        let fired: Vec<Vec<Kind>> = std::iter::repeat_n(cpu, 10).chain([away]).chain(std::iter::repeat_n(cpu, 10)).map(|s| w.step(&s, 1.0)).collect();
        assert!(fired.iter().all(Vec::is_empty), "{fired:?}");
    }

    /// In play: the title's tick running 20 s without a break; without the tick, 30 s after the
    /// world's load.
    #[test]
    fn in_play_follows_the_titles_tick() {
        assert!(!in_play(Some(0), Some(Duration::from_secs(600))));
        assert!(!in_play(Some(19_999), Some(Duration::from_secs(600))));
        assert!(in_play(Some(20_000), None));
        assert!(!in_play(None, Some(Duration::from_secs(29))));
        assert!(in_play(None, Some(Duration::from_secs(30))));
        assert!(!in_play(None, None));
    }

    #[test]
    fn a_budget_cut_counts_past_the_usual_fall() {
        // The game at 92 % of the cut budget.
        let cut = |system_mb: u64, peak_mb: u64| {
            let v = Vram { used: system_mb * 92 / 100 * MIB, budget: system_mb * MIB, system: system_mb * MIB, peak: peak_mb * MIB, ..Default::default() };
            judge(Kind::VramCut, &Sample { vram: Some(v), ..world() })
        };
        // The fall at the world's first frames on a 16 GB card: 940 MB of 15,600, 6 %.
        assert_eq!(cut(14_660, 15_600), Judged::Clear);
        assert_eq!(cut(13_900, 15_600), Judged::Between);
        assert_eq!(cut(13_000, 15_600), Judged::Over);
        // A small card: 15 % of its highest budget (900 MB of 6000), not 800 MB.
        assert_eq!(cut(5_000, 6_000), Judged::Over);
        assert_eq!(cut(5_200, 6_000), Judged::Between);
        assert_eq!(cut(5_700, 6_000), Judged::Clear);
        // A smaller one still: at least 768 MB, whatever its share.
        assert_eq!(cut(3_400, 4_000), Judged::Between);
        assert_eq!(cut(3_200, 4_000), Judged::Over);
        // Far under the cut budget: no trouble.
        let far = Vram { used: 6_000 * MIB, budget: 13_000 * MIB, system: 13_000 * MIB, peak: 15_600 * MIB, ..Default::default() };
        assert_eq!(judge(Kind::VramCut, &Sample { vram: Some(far), ..world() }), Judged::Clear);
    }

    #[test]
    fn the_pcs_memory_warns_when_free_commit_or_paging_runs_short() {
        let ram = |free_mb: u64, total_gb: u64, commit_gb: u64, paging: Option<f32>| {
            let r = Ram { free: free_mb * MIB, total: total_gb * GB, commit_left: commit_gb * GB, paging_mb_s: paging };
            judge(Kind::Ram, &Sample { ram: Some(r), ..world() })
        };
        assert_eq!(ram(800, 16, 10, None), Judged::Over);
        assert_eq!(ram(4000, 16, 1, None), Judged::Over);
        assert_eq!(ram(1500, 16, 10, Some(20.0)), Judged::Over);
        // Paging with memory to spare is files read, not memory paged back.
        assert_eq!(ram(8000, 16, 10, Some(20.0)), Judged::Between);
        assert_eq!(ram(4000, 16, 10, Some(0.5)), Judged::Clear);
        assert_eq!(ram(1200, 16, 10, None), Judged::Between);
        // On 64 GB, 5 % is 3.2 GB.
        assert_eq!(ram(3000, 64, 30, None), Judged::Over);
    }

    #[test]
    fn the_processor_is_told_apart_from_the_card() {
        let at = |thread: f32, process: f32, busy: f32| {
            let s = Sample { cpu: Some(Cpu { process, busiest: Some(thread) }), card_busy: Some(busy), fps: Some(48.0), ..world() };
            (judge(Kind::Cpu, &s), judge(Kind::Gpu, &s))
        };
        // A recording thread at 97 %, the card waiting: the processor.
        assert_eq!(at(97.0, 40.0, 70.0).0, Judged::Over);
        // All the processors busy, the card waiting: the processor.
        assert_eq!(at(60.0, 93.0, 70.0).0, Judged::Over);
        // The card full: not the processor, whatever the threads.
        assert_eq!(at(97.0, 40.0, 99.0).0, Judged::Clear);
        // Nothing near full anywhere (a frame cap): neither.
        assert_eq!(at(50.0, 30.0, 60.0), (Judged::Clear, Judged::Clear));
        // The card full at 48 fps: between for the card (not under 45).
        assert_eq!(at(50.0, 30.0, 99.0).1, Judged::Between);
        let slow = Sample { card_busy: Some(99.0), fps: Some(38.0), ..world() };
        assert_eq!(judge(Kind::Gpu, &slow), Judged::Over);
        // While pipelines are made the processor is theirs: no start.
        let compiling = Sample { compiling: true, cpu: Some(Cpu { process: 99.0, busiest: Some(99.0) }), card_busy: Some(40.0), fps: Some(30.0), ..world() };
        assert_eq!(judge(Kind::Cpu, &compiling), Judged::Between);
        // Not playing (another window has the focus): neither starts.
        let away = Sample { playing: false, ..slow };
        assert_eq!(judge(Kind::Gpu, &away), Judged::Between);
    }

    /// At the frame-rate cap chosen nothing holds the frames back: no processor's or card's card,
    /// however busy; under it, they count.
    #[test]
    fn at_the_frame_rate_cap_there_is_no_processor_warning() {
        let at = |fps: f32, cap: Option<f32>| {
            let s = Sample { cpu: Some(Cpu { process: 95.0, busiest: Some(99.0) }), card_busy: Some(50.0), fps: Some(fps), cap_fps: cap, ..world() };
            judge(Kind::Cpu, &s)
        };
        assert_eq!(at(59.5, Some(60.0)), Judged::Clear);
        assert_eq!(at(57.5, Some(60.0)), Judged::Clear);
        assert_eq!(at(45.0, Some(60.0)), Judged::Over);
        assert_eq!(at(119.0, Some(120.0)), Judged::Clear);
        assert_eq!(at(59.0, None), Judged::Over);
        let capped = Sample { cpu: Some(Cpu { process: 95.0, busiest: Some(99.0) }), card_busy: Some(50.0), fps: Some(59.8), cap_fps: Some(60.0), ..world() };
        assert_eq!(shows(Kind::Cpu, std::iter::repeat_n(capped, 300)), Vec::<u32>::new());
        // A 30 Hz scene the title asks for, the card full at 30 fps: not the card's.
        let thirty = Sample { card_busy: Some(99.0), fps: Some(29.8), cap_fps: Some(30.0), ..world() };
        assert_eq!(judge(Kind::Gpu, &thirty), Judged::Clear);
    }

    #[test]
    fn the_card_waits_out_its_hold_for_a_processor_limit() {
        let s = Sample { cpu: Some(Cpu { process: 40.0, busiest: Some(98.0) }), card_busy: Some(60.0), fps: Some(41.0), ..world() };
        assert_eq!(shows(Kind::Cpu, std::iter::repeat_n(s, 60)), vec![15]);
        let g = Sample { card_busy: Some(99.0), fps: Some(38.0), ..world() };
        assert_eq!(shows(Kind::Gpu, std::iter::repeat_n(g, 60)), vec![30]);
    }

    #[test]
    fn the_disk_warns_under_two_gigabytes() {
        let disk = |gb10: u64| judge(Kind::Disk, &Sample { disk: Some((gb10 * GB / 10, *b"D:")), ..world() });
        assert_eq!(disk(15), Judged::Over);
        assert_eq!(disk(25), Judged::Between);
        assert_eq!(disk(40), Judged::Clear);
    }

    #[test]
    fn the_switch_is_on_unless_turned_off() {
        assert!(on_from(None));
        assert!(on_from(Some("1")));
        assert!(on_from(Some("")));
        for off in ["0", "off", " OFF ", "false", "no"] {
            assert!(!on_from(Some(off)), "{off}");
        }
    }

    #[test]
    fn a_click_lands_on_the_card_through_the_windows_stretch() {
        let p = super::super::Placed { output: (1920, 1080), at: (760, 14), size: (400, 120) };
        assert!(hits((960, 60), (1920, 1080), p));
        assert!(!hits((960, 200), (1920, 1080), p));
        // A window half the output's size: the click's place doubles.
        assert!(hits((480, 30), (960, 540), p));
        assert!(!hits((300, 30), (960, 540), p));
    }

    fn every_card() -> Vec<(Kind, Sample)> {
        let v = Vram { used: 8300 * MIB, budget: 7900 * MIB, system: 6200 * MIB, peak: 7900 * MIB, shared: 900 * MIB, small: false, pressure: Some(4) };
        let r = Ram { free: 900 * MIB, total: 16 * GB, commit_left: 6 * GB, paging_mb_s: Some(30.0) };
        let s = Sample {
            upscaler: true,
            vram: Some(v),
            ram: Some(r),
            cpu: Some(Cpu { process: 45.0, busiest: Some(98.0) }),
            card_busy: Some(62.0),
            fps: Some(41.0),
            disk: Some((1500 * MIB, *b"D:")),
            ..world()
        };
        let mut out: Vec<(Kind, Sample)> = KINDS.into_iter().map(|k| (k, s)).collect();
        // The two other texts of the PC's memory.
        out.push((Kind::Ram, Sample { ram: Some(Ram { commit_left: GB, ..r }), ..s }));
        out.push((Kind::Ram, Sample { ram: Some(Ram { free: 1500 * MIB, ..r }), ..s }));
        // Without an upscaler, and the processor full as a whole with no thread full.
        out.push((Kind::VramFull, Sample { upscaler: false, ..s }));
        out.push((Kind::Cpu, Sample { cpu: Some(Cpu { process: 93.0, busiest: Some(61.0) }), ..s }));
        out.push((Kind::Gpu, Sample { upscaler: false, ..s }));
        out
    }

    /// The messages of one language's file (`locales/<tag>.json`, a message a line), by key.
    fn messages(tag: &str) -> std::collections::HashMap<String, String> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales").join(format!("{tag}.json"));
        let text = std::fs::read_to_string(&path).expect("the language's file");
        text.lines()
            .filter_map(|l| {
                let l = l.trim().trim_end_matches(',');
                let (k, v) = l.split_once("\": \"")?;
                Some((k.trim_start_matches('"').to_owned(), v.trim_end_matches('"').to_owned()))
            })
            .collect()
    }

    /// The numbered places (`{0}`...) of a message.
    fn places(text: &str) -> Vec<String> {
        let mut out: Vec<String> = text.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|(n, _)| n.to_owned()).collect();
        out.sort();
        out
    }

    /// Every message of the warnings in every language's file, with the English one's numbered
    /// places, and the rows the cards name there too; no upscaler named by its maker (DLSS is
    /// NVIDIA's, FSR AMD's: the texts name the menu's rows, never an upscaler).
    #[test]
    fn every_language_has_the_warnings_words() {
        let english = messages("en");
        let ours: Vec<&String> = english.keys().filter(|k| k.starts_with("warnings.") || k.starts_with("look.start.perf_warnings.")).collect();
        assert!(ours.len() >= 20, "{ours:?}");
        let tags = ["en", "pt-BR", "de", "es", "fr", "it", "pl", "ru", "tr", "zh-CN", "zh-TW"];
        let named = [
            "look.tab.upscaling", "look.tab.display", "look.tab.hud", "setting.texture_detail.label", "setting.upscaler_mode.label",
            "setting.crowd_density.label", "setting.traffic_density.label", "setting.frame_rate.label", "menu.choice.balanced", "setting.scaling_mode.label",
            "menu.choice.performance",
        ];
        for tag in tags {
            let m = messages(tag);
            for key in &ours {
                let text = m.get(*key).unwrap_or_else(|| panic!("{tag}: no {key}"));
                assert_eq!(places(text), places(&english[*key]), "{tag} {key}: {text}");
                let upper = text.to_uppercase();
                assert!(!upper.contains("DLSS") && !upper.contains("FSR") && !upper.contains("XESS"), "{tag} {key}: {text}");
                if *key != "warnings.decimal" && tag != "en" {
                    assert_ne!(text, &english[*key], "{tag} {key}: not translated");
                }
            }
            for key in named {
                assert!(m.contains_key(key), "{tag}: no {key}");
            }
            assert!(matches!(m["warnings.decimal"].as_str(), "." | ","), "{tag}");
        }
    }

    /// Every card's words (in English, the tests' language): all there, the figures in them, and
    /// the menu's rows named as the menu names them.
    #[test]
    fn every_card_has_its_words() {
        for (kind, s) in every_card() {
            let w = words(kind, &s);
            for text in [&w.title, &w.what, &w.action, &w.close] {
                assert!(!text.starts_with("warnings.") && !text.contains('{'), "{kind:?}: {text}");
                let upper = text.to_uppercase();
                assert!(!upper.contains("DLSS") && !upper.contains("FSR") && !upper.contains("XESS"), "{kind:?}: {text}");
            }
            // The render size's row that does something as the menu stands.
            let (size, idle) = if s.upscaler {
                ("setting.upscaler_mode.label", "setting.scaling_mode.label")
            } else {
                ("setting.scaling_mode.label", "setting.upscaler_mode.label")
            };
            let rows = match kind {
                Kind::VramFull => vec!["setting.texture_detail.label", size],
                Kind::VramCut => vec!["setting.texture_detail.label"],
                Kind::Cpu => vec!["setting.crowd_density.label", "setting.traffic_density.label", "setting.frame_rate.label"],
                Kind::Gpu => vec![size],
                Kind::Ram | Kind::Disk => vec![],
            };
            for row in rows {
                assert!(w.action.contains(clancy_core::i18n::text(row)), "{kind:?}: {}", w.action);
            }
            assert!(!w.action.contains(clancy_core::i18n::text(idle)), "{kind:?}: {}", w.action);
            assert!(w.close.contains("Shift+F9") && w.close.contains(clancy_core::i18n::text("look.start.perf_warnings.label")));
        }
        let cards = every_card();
        assert_eq!(
            words(Kind::VramFull, &cards[0].1).what,
            "8.1 of 7.7 GB in use, past the budget: the card reads the rest from the PC\u{2019}s memory and the game stutters."
        );
        // The processor: a thread's words for a full thread, the whole's for the whole.
        assert!(words(Kind::Cpu, &cards[0].1).what.starts_with("A game thread is 98% busy"));
        let whole = words(Kind::Cpu, &cards[9].1).what;
        assert!(whole.starts_with("The game uses 93% of all") && !whole.contains("thread"), "{whole}");
        assert!(words(Kind::Ram, &cards[6].1).what.contains("virtual memory"));
        assert!(words(Kind::Ram, &cards[7].1).what.contains("30 MB/s"));
        assert!(words(Kind::Disk, &cards[0].1).action.contains("D:"));
    }

    /// A card fired shows under the top, waits there, and Shift+F9 or a click closes it once; a
    /// second fired while one shows waits for it to go and the pause after.
    #[test]
    fn a_card_shows_and_is_closed() {
        let shown = || super::super::SLOTS[super::super::Place::Warning as usize].shown.load(std::sync::atomic::Ordering::Acquire);
        let s = Sample { cpu: Some(Cpu { process: 40.0, busiest: Some(98.0) }), card_busy: Some(60.0), ..vram(8800, 7900) };
        let mut w = Watch::default();
        let mut fired = Vec::new();
        for _ in 0..30 {
            fired.extend(w.step(&s, 1.0));
        }
        assert_eq!(fired, vec![Kind::Cpu, Kind::VramFull]);
        cards_after(&w, &fired, &s, 1.0);
        assert!(shown());
        let showing = |k: Kind| CARDS.lock().unwrap_or_else(|e| e.into_inner()).showing.as_ref().is_some_and(|c| c.kind == k);
        assert!(showing(Kind::Cpu));
        // The card memory's waits while the processor's shows.
        cards_after(&w, &[], &s, 1.0);
        assert!(showing(Kind::Cpu));
        assert!(dismiss());
        assert!(!shown());
        assert!(!dismiss());
        // The pause after a card: the next waits for it.
        cards_after(&w, &[], &s, 1.0);
        assert!(!shown());
        CARDS.lock().unwrap_or_else(|e| e.into_inner()).gone_at = Some(Instant::now() - BETWEEN_CARDS);
        cards_after(&w, &[], &s, 1.0);
        assert!(showing(Kind::VramFull) && shown());
        // Out of front: off the screen, and the time out of front does not count.
        let away = Sample { playing: false, ..s };
        cards_after(&w, &[], &away, 60.0);
        assert!(showing(Kind::VramFull) && !shown());
        cards_after(&w, &[], &s, 1.0);
        assert!(showing(Kind::VramFull) && shown());
        // Its time in play up: it goes.
        cards_after(&w, &[], &s, SHOWN_FOR.as_secs_f32());
        assert!(!showing(Kind::VramFull) && !shown());
        assert!(!dismiss());
        // (In the same test: the cards are one for the process.)
        a_waiting_card_waits_for_play();
    }

    /// Nothing waiting shows out of play (a loading screen).
    fn a_waiting_card_waits_for_play() {
        let shown = || super::super::SLOTS[super::super::Place::Warning as usize].shown.load(std::sync::atomic::Ordering::Acquire);
        let disk = Sample { disk: Some((GB, *b"D:")), ..world() };
        let mut w = Watch::default();
        let mut fired = Vec::new();
        for _ in 0..10 {
            fired.extend(w.step(&disk, 1.0));
        }
        assert_eq!(fired, vec![Kind::Disk]);
        CARDS.lock().unwrap_or_else(|e| e.into_inner()).gone_at = Some(Instant::now() - BETWEEN_CARDS);
        let loading = Sample { in_world: false, ..disk };
        cards_after(&w, &fired, &loading, 1.0);
        assert!(CARDS.lock().unwrap_or_else(|e| e.into_inner()).showing.is_none());
        cards_after(&w, &[], &disk, 1.0);
        assert!(shown());
        assert!(dismiss());
    }

    /// The log's lines carry the numbers.
    #[test]
    fn the_log_lines_carry_the_numbers() {
        let cards = every_card();
        let line = |k: Kind| log_line(k, &cards.iter().find(|c| c.0 == k).expect("a card").1);
        assert!(line(Kind::VramFull).contains("8300 MB of a budget of 7900 MB (105.1%)"), "{}", line(Kind::VramFull));
        assert!(line(Kind::VramFull).contains("streaming pressure 4 of 4; 41 fps"), "{}", line(Kind::VramFull));
        assert!(line(Kind::VramCut).contains("the system's budget 6200 MB, its highest in play 7900 MB"));
        assert!(line(Kind::Ram).contains("free 900 MB of 16384 MB") && line(Kind::Ram).contains("30.0 MB/s"));
        assert!(line(Kind::Cpu).contains("thread 98%") && line(Kind::Cpu).contains("card busy 62%; 41 fps"));
        assert!(line(Kind::Disk).contains("1500 MB free on D:"));
    }

    /// The cost of a look as the thread makes it, on this PC: printed (`--nocapture`).
    #[test]
    #[ignore = "a measure: cargo test --release -p clancy-gpu warnings_look_cost -- --ignored --nocapture"]
    fn warnings_look_cost() {
        // Eight threads that note themselves as recording threads and spin, as the title's do.
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let spinners: Vec<_> = (0..8)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    note_recording_thread();
                    while !stop.load(Relaxed) {
                        std::hint::spin_loop();
                    }
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(100));
        let mut looks = Looks::new();
        let _ = looks.look();
        let mut times = Vec::new();
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(100));
            let t = Instant::now();
            let s = looks.look();
            times.push(t.elapsed().as_secs_f64() * 1e6);
            std::hint::black_box(s);
        }
        // The drive's look comes every half minute: apart, on this crate's drive (no cache's
        // folder is set in a test).
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut disk: Vec<f64> = (0..10)
            .map(|_| {
                let t = Instant::now();
                std::hint::black_box(drive_free(here));
                t.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        disk.sort_by(f64::total_cmp);
        let disk_us = disk[5];
        assert!(drive_free(here).is_some_and(|(free, _)| free > 0));
        // The card's memory: no host in a test, so the system's two queries the host makes
        // (`Host::video_memory_groups`), on the first adapter.
        let vram_us = {
            use windows::Win32::Graphics::Dxgi::*;
            use windows::core::Interface;
            // SAFETY: a factory and the first adapter, asked for their memory only.
            let adapter: Option<IDXGIAdapter3> = unsafe { CreateDXGIFactory1::<IDXGIFactory1>().ok().and_then(|f| f.EnumAdapters1(0).ok()).and_then(|a| a.cast().ok()) };
            adapter.map(|a| {
                let mut t: Vec<f64> = (0..10)
                    .map(|_| {
                        let mut own = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                        let at = Instant::now();
                        // SAFETY: plain queries that fill our structures.
                        unsafe {
                            let _ = a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut own);
                            let _ = a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared);
                        }
                        at.elapsed().as_secs_f64() * 1e6
                    })
                    .collect();
                t.sort_by(f64::total_cmp);
                t[5]
            })
        };
        // A second's worth since the last look, for the processor times' ticks.
        std::thread::sleep(Duration::from_millis(500));
        let s = looks.look();
        stop.store(true, Relaxed);
        for t in spinners {
            let _ = t.join();
        }
        times.sort_by(f64::total_cmp);
        println!(
            "a look: median {:.0} us, slowest {:.0} us of 30 ({} recording threads), without the card's memory; the card's \
             memory's two queries {} us; the drive's look {:.0} us; last: {s:?}",
            times[15],
            times[29],
            looks.threads.len(),
            vram_us.map_or("-".to_owned(), |v| format!("{v:.0}")),
            disk_us
        );
        assert!(s.cpu.is_some_and(|c| c.busiest.is_some_and(|b| b > 50.0)), "{s:?}");
    }
}
