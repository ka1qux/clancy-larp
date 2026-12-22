//! The HDR calibration (F10, Display tab, HDR section: "Calibrate HDR"): a screen of test patterns
//! in HDR10 (`clancy_gpu::overlay::hdrcal`) on which the player sets the peak brightness and the
//! paper white, and checks the black, with the keyboard, the mouse or a pad.
//!
//! - It starts from what is kept: a row's value, else the variable's, else Windows' peak
//!   (`IDXGIOutput6::GetDesc1`, [`clancy_gpu::hdr::reported`]) for the peak and the layer's 150
//!   nits for the paper white. What Windows reports is shown beside the value.
//! - The values are the rows' own choices, stepped through in order (←/→, LB/RB, the wheel, the
//!   card's arrows); X goes back to where the step started, Y to the step before, A on, B cancels.
//! - The paper white is shown at once while it is tried (the card and the game's interface are
//!   drawn at it); the peak is the title's at the next start.
//! - Finished, the values changed are written to the same rows as F10's (`hdr_peak_nits`,
//!   `hdr_paper_white`); a row a variable fixes is shown and never written. Cancelled (B, Escape,
//!   the cross, or the menu closed), nothing is written and the paper white goes back.
//!
//! The black has no row: the step shows squares just above black for the player to check the
//! display's own black level.

use clancy_game::settings::Target;
use clancy_gpu::overlay::hdrcal::{self as screen, BLACK_STEPS, Hit, Screen, Step, Words};

use super::State;
use super::look::Mouse;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

const PEAK_KEY: &str = "hdr_peak_nits";
const WHITE_KEY: &str = "hdr_paper_white";
/// The peak where Windows gives none: the layer's (`clancy_gpu::hdr::display_info`).
const PEAK_FALLBACK: f64 = 1000.0;
/// The paper white with nothing set: the layer's (`clancy_gpu::hdr::paper_white`).
const WHITE_DEFAULT: f64 = 150.0;

fn t(key: &str) -> &str {
    clancy_core::i18n::text(key)
}

/// A row the calibration sets: the option's index, the choice picked, the choice it started at,
/// and whether a variable fixes it (then it is shown and not moved).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    opt: usize,
    at: usize,
    start: usize,
    fixed: bool,
}

/// The calibration while it shows.
pub(super) struct Cal {
    step: Step,
    peak: Row,
    white: Row,
    /// What Windows said of the display when it was opened.
    reported: Option<clancy_gpu::hdr::Reported>,
}

/// Why the calibration cannot be opened: the message key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// Windows has the display in SDR.
    WindowsOff,
    /// The layer's HDR10 output is off (the row, the video output, the variable).
    LayerOff,
    /// Asked for, but this run does not present HDR10: for the next start.
    NotNow,
}

impl Why {
    pub(super) fn key(self) -> &'static str {
        match self {
            Why::WindowsOff => "look.hdrcal.off.windows",
            Why::LayerOff => "look.hdrcal.off.layer",
            Why::NotNow => "look.hdrcal.off.restart",
        }
    }
}

/// Whether the calibration can be opened: only while the swap chain presents HDR10 (`active`) and
/// Windows has not said the display is in SDR (its HDR switch can be turned off while the game
/// runs: the swap chain keeps HDR10, and Windows brings the patterns down to SDR, where they mean
/// nothing); else why not, from what Windows says of the display (none: not read yet, or it could
/// not be asked) and whether HDR10 is asked for by the layer's settings.
fn why_not_of(active: bool, windows_hdr: Option<bool>, asked: bool) -> Option<Why> {
    match (active, windows_hdr) {
        (_, Some(false)) => Some(Why::WindowsOff),
        (true, _) => None,
        (false, _) if !asked => Some(Why::LayerOff),
        (false, _) => Some(Why::NotNow),
    }
}

/// Whether HDR10 output is asked for: by this run, or for the next start by the `hdr` row or the
/// video output (`+output`) as they stand now.
fn hdr_asked(s: &State) -> bool {
    let row = s.opts.iter().find(|o| o.def.target == Target::HdrOutput).is_some_and(|o| match &o.env {
        Some((_, v)) => *v >= 0.5,
        None => o.wanted.is_some_and(|i| o.def.choices[i].value >= 0.5),
    });
    let output = std::env::var("CLANCY_HDR").is_ok_and(|v| v.trim() == "1") || menu::value(s, "output").as_deref() == Some("1");
    clancy_gpu::hdr::hdr_enabled() || row || output
}

/// Why the calibration cannot be opened now, if it cannot. What Windows says is the last read
/// ([`menu_opened`], and each second while the calibration shows): DXGI is never asked here, on
/// the input's thread with the settings' lock held.
pub(super) fn why_not(s: &State) -> Option<Why> {
    why_not_of(clancy_gpu::hdr::hdr_active(), clancy_gpu::hdr::reported().map(|r| r.hdr), hdr_asked(s))
}

/// The menu opens: what Windows says of the display read again, and the patterns' pipeline made
/// if HDR10 is presented, both on threads of their own. The answer is taken by [`poll`].
pub(super) fn menu_opened() {
    if cfg!(test) {
        return;
    }
    clancy_gpu::hdr::read_reported();
    clancy_gpu::overlay::hdrcal::prepare();
}

/// What a new read of the display does: the calibration closed (Windows turned its HDR off while
/// it showed), the screen shown again (what it says changed), or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    Close,
    Show,
    Nothing,
}

fn on_read(calibrating: Option<Option<clancy_gpu::hdr::Reported>>, now: Option<clancy_gpu::hdr::Reported>) -> Read {
    match calibrating {
        Some(_) if now.is_some_and(|r| !r.hdr) => Read::Close,
        Some(was) if was == now || now.is_none() => Read::Nothing,
        _ => Read::Show,
    }
}

/// Windows turned its HDR off while the calibration showed: closed as cancelled (nothing written,
/// the paper white back), with why.
fn closed_by_windows(s: &mut State) {
    if end(s).is_some() {
        s.menu.note = Some(t("look.hdrcal.closed.windows").to_owned());
    }
}

/// At each poll of the input: a read of the display ended since the last poll is taken (the menu's
/// HDR row and help say it; the calibration closes if Windows turned its HDR off, as cancelled,
/// with the paper white back). True if the menu is to be shown again.
pub(super) fn poll(s: &mut State) -> bool {
    let reads = clancy_gpu::hdr::reported_reads();
    if reads == s.menu.look.hdr_reads {
        return false;
    }
    s.menu.look.hdr_reads = reads;
    let now = clancy_gpu::hdr::reported();
    match on_read(s.menu.look.hdrcal.as_ref().map(|c| c.reported), now) {
        Read::Close => {
            tracing::info!(windows = ?now, "settings menu: HDR calibration closed, Windows has the display in SDR");
            closed_by_windows(s);
            true
        }
        Read::Show => {
            if let Some(cal) = s.menu.look.hdrcal.as_mut() {
                cal.reported = now;
            }
            true
        }
        Read::Nothing => false,
    }
}

/// The index of the value of `values` nearest `nits`, by their ratio (a step of 50 at 400 nits is
/// as far as one of 125 at 1000).
fn nearest(values: &[f64], nits: f64) -> usize {
    let far = |v: f64| (v.max(1e-6) / nits.max(1e-6)).ln().abs();
    (0..values.len()).min_by(|&a, &b| far(values[a]).total_cmp(&far(values[b]))).unwrap_or(0)
}

/// Where a row starts: at the variable's value where one fixes it, else at the row's value, else
/// at `fallback` (Windows' peak, the layer's paper white), each as the nearest of its values.
fn start_of(values: &[f64], wanted: Option<usize>, env: Option<f64>, fallback: f64) -> usize {
    match (env, wanted) {
        (Some(v), _) => nearest(values, v),
        (None, Some(i)) => i.min(values.len().saturating_sub(1)),
        (None, None) => nearest(values, fallback),
    }
}

/// One step from `at` among `n` values, up or down; it stops at the ends.
fn stepped(at: usize, n: usize, up: bool) -> usize {
    if up { (at + 1).min(n.saturating_sub(1)) } else { at.saturating_sub(1) }
}

fn values(s: &State, row: Row) -> Vec<f64> {
    s.opts[row.opt].def.choices.iter().map(|c| c.value).collect()
}

/// The row's value as it is tried: the choice picked, or the variable's own number where one
/// fixes the row (which need not be one of the choices).
fn value(s: &State, row: Row) -> f64 {
    let o = &s.opts[row.opt];
    match &o.env {
        Some((_, v)) => *v,
        None => o.def.choices[row.at].value,
    }
}

fn row(s: &State, key: &str, fallback: f64) -> Option<Row> {
    let opt = s.opts.iter().position(|o| o.def.key == key)?;
    let o = &s.opts[opt];
    let values: Vec<f64> = o.def.choices.iter().map(|c| c.value).collect();
    if values.is_empty() {
        return None;
    }
    let env = o.env.as_ref().map(|e| e.1);
    let start = start_of(&values, o.wanted, env, fallback);
    Some(Row { opt, at: start, start, fixed: env.is_some() })
}

/// Opens the calibration over the menu; why not if it cannot be.
pub(super) fn open(s: &mut State) -> Result<(), Why> {
    if let Some(why) = why_not(s) {
        return Err(why);
    }
    let reported = clancy_gpu::hdr::reported();
    let peak_fallback = reported.and_then(|r| r.max).map_or(PEAK_FALLBACK, f64::from);
    let (Some(peak), Some(white)) = (row(s, PEAK_KEY, peak_fallback), row(s, WHITE_KEY, WHITE_DEFAULT)) else {
        return Err(Why::NotNow);
    };
    s.menu.look.choosing = None;
    s.menu.note = None;
    s.menu.look.hdrcal = Some(Cal { step: Step::Peak, peak, white, reported });
    // (No picture of the menu's card painted after this is shown over the calibration; the one
    // shown stays until the calibration's card and patterns take its place together.)
    clancy_gpu::overlay::card::retire();
    // (Made when the menu opened; else now, off this thread.)
    clancy_gpu::overlay::hdrcal::prepare();
    // Windows' HDR switch watched while it shows.
    clancy_gpu::hdr::watch_reported(true);
    tracing::info!(
        peak = value(s, peak),
        paper_white = value(s, white),
        windows = ?reported,
        "settings menu: HDR calibration opened"
    );
    Ok(())
}

/// The paper white the game is drawn at: the one tried while the calibration shows, else the
/// row's as this run has it.
fn preview_white(s: &State) {
    let Some(cal) = &s.menu.look.hdrcal else { return };
    if !cal.white.fixed {
        clancy_gpu::hdr::ask_paper_white(Some(value(s, cal.white) as f32));
    }
}

/// The calibration taken off: its screen, and the paper white back to the row's.
fn end(s: &mut State) -> Option<Cal> {
    let cal = s.menu.look.hdrcal.take()?;
    screen::retire();
    clancy_gpu::hdr::watch_reported(false);
    let o = &s.opts[cal.white.opt];
    super::ours(o.def.target, o.written());
    Some(cal)
}

/// Finished: the values changed written to their rows, and a line saying what was kept.
fn finish(s: &mut State) {
    let Some(cal) = end(s) else { return };
    let mut changed = false;
    for row in [cal.peak, cal.white] {
        if !row.fixed && row.at != row.start {
            menu::change(s, row.opt, Some(row.at));
            changed = true;
        }
    }
    s.menu.note = Some(if changed {
        clancy_core::i18n::format("look.hdrcal.saved", &[&nits_text(value(s, cal.peak)), &nits_text(value(s, cal.white))])
    } else {
        t("look.hdrcal.unchanged").to_owned()
    });
}

/// Cancelled: nothing written.
fn cancel(s: &mut State) {
    if end(s).is_some() {
        s.menu.note = Some(t("look.hdrcal.cancelled").to_owned());
    }
}

/// The menu closes: the calibration with it, as cancelled.
pub(super) fn close(s: &mut State) {
    end(s);
}

/// The step before and after `step`.
fn before(step: Step) -> Option<Step> {
    Step::ALL.get(step.index().checked_sub(1)?).copied()
}

fn after(step: Step) -> Option<Step> {
    Step::ALL.get(step.index() + 1).copied()
}

/// The calibration's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act(s: &mut State, act: u32) {
    let Some(cal) = s.menu.look.hdrcal.as_mut() else { return };
    if act & BACK != 0 {
        cancel(s);
        return;
    }
    if act & CONFIRM != 0 {
        match after(cal.step) {
            Some(next) => cal.step = next,
            None => finish(s),
        }
        return;
    }
    if act & RESET_ALL != 0 {
        if let Some(back) = before(cal.step) {
            cal.step = back;
        }
        return;
    }
    let row = match cal.step {
        Step::Peak => &mut cal.peak,
        Step::PaperWhite => &mut cal.white,
        Step::Black => return,
    };
    if row.fixed {
        return;
    }
    let n = s.opts[row.opt].def.choices.len();
    if act & RESET != 0 {
        row.at = row.start;
    } else if act & (RIGHT | NEXT_PAGE | UP) != 0 {
        row.at = stepped(row.at, n, true);
    } else if act & (LEFT | PREV_PAGE | DOWN) != 0 {
        row.at = stepped(row.at, n, false);
    } else {
        return;
    }
    if cal.step == Step::PaperWhite {
        preview_white(s);
    }
}

/// A step picked by its tag.
fn go_to(s: &mut State, i: usize) {
    if let (Some(cal), Some(&step)) = (s.menu.look.hdrcal.as_mut(), Step::ALL.get(i)) {
        cal.step = step;
    }
}

/// The calibration's share of what the mouse did, with the pointer over `hit` of its card (none:
/// off it). True if it is to be shown again.
pub(super) fn on_mouse(s: &mut State, event: Mouse, hit: Option<Hit>) -> bool {
    if event != Mouse::Move {
        s.menu.look.pad = false;
    }
    match event {
        Mouse::Move => false,
        Mouse::Wheel(delta) if delta != 0 => {
            act(s, if delta > 0 { RIGHT } else { LEFT });
            true
        }
        Mouse::Wheel(_) => false,
        Mouse::Click => {
            match hit {
                Some(Hit::Close) => act(s, BACK),
                Some(Hit::Lower) => act(s, LEFT),
                Some(Hit::Raise) => act(s, RIGHT),
                Some(Hit::Step(i)) => go_to(s, i),
                Some(Hit::Button(i)) => act(s, [0, RESET, RESET_ALL, CONFIRM, BACK][i.min(4)]),
                Some(Hit::Card) | None => return false,
            }
            true
        }
    }
}

/// A number of nits as the card writes it: whole from 10 up, else with the decimals it needs, in
/// the language's decimal mark.
fn nits_text(v: f64) -> String {
    clancy_core::i18n::format("look.hdrcal.nits", &[&nits_number(v)])
}

/// [`nits_text`]'s number alone.
fn nits_number(v: f64) -> String {
    let n = if v >= 10.0 {
        format!("{v:.0}")
    } else {
        let s = if v >= 1.0 { format!("{v:.1}") } else { format!("{v:.3}") };
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    n.replace('.', t("cost.decimal"))
}

/// What a row keeps now, in words: its value, or its default.
fn kept(s: &State, row: Row, default: &str) -> String {
    let o = &s.opts[row.opt];
    let now = match (&o.env, o.wanted) {
        (Some((_, v)), _) => nits_text(*v),
        (None, Some(i)) => nits_text(o.def.choices[i].value),
        (None, None) => clancy_core::i18n::format("look.hdrcal.fact.default", &[&default]),
    };
    clancy_core::i18n::format("look.hdrcal.fact.kept", &[&now])
}

/// What Windows says of the display, as lines.
fn windows_facts(r: Option<clancy_gpu::hdr::Reported>) -> Vec<String> {
    let peak = r.and_then(|r| r.max);
    let least = r.and_then(|r| r.min);
    if peak.is_none() && least.is_none() {
        return vec![t("look.hdrcal.fact.windows_none").to_owned()];
    }
    let mut lines = Vec::new();
    if let Some(p) = peak {
        lines.push(clancy_core::i18n::format("look.hdrcal.fact.windows_peak", &[&nits_text(f64::from(p))]));
    }
    if let Some(m) = least {
        lines.push(clancy_core::i18n::format("look.hdrcal.fact.windows_least", &[&nits_text(f64::from(m))]));
    }
    lines
}

/// The screen for the calibration as it stands.
fn screen_of(s: &State, cal: &Cal) -> Screen {
    let (row, text) = match cal.step {
        Step::Peak => (Some(cal.peak), "look.hdrcal.text.peak"),
        Step::PaperWhite => (Some(cal.white), "look.hdrcal.text.paper_white"),
        Step::Black => (None, "look.hdrcal.text.black"),
    };
    let fixed_note = |row: Row| {
        let var = s.opts[row.opt].def.env.unwrap_or_default();
        clancy_core::i18n::format("look.hdrcal.note.fixed", &[&var])
    };
    let mut facts = windows_facts(cal.reported);
    let (shown, note) = match cal.step {
        Step::Peak => {
            facts.push(kept(s, cal.peak, t("look.hdrcal.fact.display_own")));
            let note = if cal.peak.fixed { fixed_note(cal.peak) } else { t("look.hdrcal.note.next_start").to_owned() };
            (nits_text(value(s, cal.peak)), Some(note))
        }
        Step::PaperWhite => {
            facts = vec![
                kept(s, cal.white, &nits_text(WHITE_DEFAULT)),
                clancy_core::i18n::format("look.hdrcal.fact.sun", &[&nits_text(value(s, cal.peak))]),
            ];
            let note = if cal.white.fixed { fixed_note(cal.white) } else { t("look.hdrcal.note.live").to_owned() };
            (nits_text(value(s, cal.white)), Some(note))
        }
        Step::Black => {
            // (The unit once, at the end of the line.)
            let squares: Vec<String> = BLACK_STEPS.iter().map(|&v| nits_number(f64::from(v))).collect();
            (clancy_core::i18n::format("look.hdrcal.black.values", &[&squares.join(" · ")]), None)
        }
    };
    let (lower, raise) = match row {
        Some(r) if !r.fixed => (r.at > 0, r.at + 1 < values(s, r).len()),
        _ => (false, false),
    };
    let adjusting = row.is_some_and(|r| !r.fixed);
    let word = |on: bool, key: &str| if on { t(key).to_owned() } else { String::new() };
    let last = after(cal.step).is_none();
    Screen {
        step: cal.step,
        nits: row.map_or(0.0, |r| value(s, r) as f32),
        peak: value(s, cal.peak) as f32,
        lower,
        raise,
        pad: s.menu.look.pad,
        words: Words {
            title: t("look.hdrcal.title").to_owned(),
            steps: [t("look.hdrcal.step.peak").to_owned(), t("look.hdrcal.step.paper_white").to_owned(), t("look.hdrcal.step.black").to_owned()],
            text: t(text).to_owned(),
            value: shown,
            facts,
            note,
            buttons: [
                (word(adjusting, "look.hdrcal.key.adjust"), 'L'),
                (word(adjusting, "look.hdrcal.key.start"), 'X'),
                (word(before(cal.step).is_some(), "look.hdrcal.key.back"), 'Y'),
                (t(if last { "look.hdrcal.key.done" } else { "look.hdrcal.key.next" }).to_owned(), 'A'),
                (t("look.hdrcal.key.cancel").to_owned(), 'B'),
            ],
        },
    }
}

/// Shows the calibration as it stands, from the next present on.
pub(super) fn show(s: &State) {
    if let Some(cal) = &s.menu.look.hdrcal {
        screen::show(screen_of(s, cal));
    }
}

/// The help under the F10 row: what Windows says of the display, as one line.
pub(super) fn windows_line() -> Option<String> {
    let facts = windows_facts(clancy_gpu::hdr::reported());
    (!facts.is_empty()).then(|| facts.join(" · "))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::settings::{Opt, SETTINGS, file};

    pub(in crate::settings) fn a_state() -> State {
        State {
            path: Default::default(),
            file: file::File::parse(""),
            opts: SETTINGS.iter().map(|def| Opt { def, wanted: None, running: None, queued: None, title: None, env: None }).collect(),
            menu: Default::default(),
            manager: None,
            live: false,
            applied: false,
        }
    }

    fn opt(s: &State, key: &str) -> usize {
        s.opts.iter().position(|o| o.def.key == key).expect(key)
    }

    fn choice(s: &State, key: &str, v: f64) -> usize {
        s.opts[opt(s, key)].def.choices.iter().position(|c| c.value == v).expect("a choice")
    }

    /// The calibration as `open` makes it, without asking the display (Windows' peak given).
    fn opened(s: &mut State, windows_peak: Option<f32>) {
        let reported = Some(clancy_gpu::hdr::Reported { hdr: true, min: Some(0.05), max: windows_peak, max_full: None });
        let peak = row(s, PEAK_KEY, windows_peak.map_or(PEAK_FALLBACK, f64::from)).unwrap();
        let white = row(s, WHITE_KEY, WHITE_DEFAULT).unwrap();
        s.menu.look.hdrcal = Some(Cal { step: Step::Peak, peak, white, reported });
    }

    fn cal(s: &State) -> &Cal {
        s.menu.look.hdrcal.as_ref().expect("calibrating")
    }

    #[test]
    fn it_opens_only_while_hdr10_is_presented_and_says_why_not() {
        assert_eq!(why_not_of(true, Some(true), false), None);
        assert_eq!(why_not_of(true, None, false), None, "not read yet: the swap chain decides");
        // Windows' HDR switch turned off while the game runs: the swap chain still says HDR10.
        assert_eq!(why_not_of(true, Some(false), true), Some(Why::WindowsOff));
        assert_eq!(why_not_of(false, Some(false), true), Some(Why::WindowsOff));
        assert_eq!(why_not_of(false, Some(true), false), Some(Why::LayerOff));
        assert_eq!(why_not_of(false, None, false), Some(Why::LayerOff));
        assert_eq!(why_not_of(false, Some(true), true), Some(Why::NotNow));
        assert_eq!(why_not_of(false, None, true), Some(Why::NotNow));
        for why in [Why::WindowsOff, Why::LayerOff, Why::NotNow] {
            assert_ne!(t(why.key()), why.key(), "{why:?} has its words");
        }
    }

    /// A read of the display while the calibration shows closes it if Windows has the display in
    /// SDR, shows it again if what it says changed; with the menu alone, it is shown again.
    #[test]
    fn a_read_of_the_display_closes_the_calibration_when_windows_turns_hdr_off() {
        use clancy_gpu::hdr::Reported;
        let on = Some(Reported { hdr: true, min: Some(0.05), max: Some(1015.0), max_full: None });
        let off = Some(Reported { hdr: false, min: None, max: None, max_full: None });
        let brighter = Some(Reported { max: Some(1450.0), ..on.unwrap() });
        assert_eq!(on_read(Some(on), off), Read::Close);
        assert_eq!(on_read(Some(None), off), Read::Close);
        assert_eq!(on_read(Some(on), on), Read::Nothing);
        assert_eq!(on_read(Some(on), None), Read::Nothing, "DXGI not asked: what was said stays");
        assert_eq!(on_read(Some(on), brighter), Read::Show);
        assert_eq!(on_read(Some(None), on), Read::Show);
        assert_eq!(on_read(None, off), Read::Show);
        assert_eq!(on_read(None, None), Read::Show);
    }

    /// Closed because Windows turned HDR off: nothing written, the paper white back, and why.
    #[test]
    fn closed_by_windows_the_paper_white_goes_back() {
        let _g = crate::settings::test_globals();
        let mut s = a_state();
        let white = opt(&s, WHITE_KEY);
        s.opts[white].wanted = Some(choice(&s, WHITE_KEY, 203.0));
        s.opts[white].running = s.opts[white].wanted;
        clancy_gpu::hdr::ask_paper_white(Some(203.0));
        opened(&mut s, Some(1015.0));
        act(&mut s, CONFIRM);
        act(&mut s, RIGHT);
        assert_eq!(clancy_gpu::hdr::paper_white(), 220.0);
        closed_by_windows(&mut s);
        assert!(s.menu.look.hdrcal.is_none());
        assert_eq!(s.menu.note.as_deref(), Some(t("look.hdrcal.closed.windows")));
        assert_eq!(s.opts[white].wanted, Some(choice(&s, WHITE_KEY, 203.0)));
        assert_eq!(clancy_gpu::hdr::paper_white(), 203.0);
        assert_ne!(t("look.hdrcal.closed.windows"), "look.hdrcal.closed.windows", "it has its words");
        clancy_gpu::hdr::ask_paper_white(None);
    }

    #[test]
    fn the_nearest_value_is_by_ratio() {
        let peaks = [250.0, 300.0, 400.0, 600.0, 1000.0, 1500.0, 4000.0];
        assert_eq!(nearest(&peaks, 1015.0), 4);
        assert_eq!(nearest(&peaks, 270.0), 0);
        assert_eq!(nearest(&peaks, 290.0), 1);
        assert_eq!(nearest(&peaks, 1e6), 6);
        assert_eq!(nearest(&peaks, 0.0), 0);
        // 1200 is nearer 1000 by ratio (1.2) than 1500 (1.25).
        assert_eq!(nearest(&peaks, 1200.0), 4);
    }

    #[test]
    fn a_row_starts_at_the_variable_then_its_value_then_windows() {
        let v = [400.0, 600.0, 800.0, 1000.0];
        assert_eq!(start_of(&v, Some(1), Some(980.0), 400.0), 3, "the variable first");
        assert_eq!(start_of(&v, Some(1), None, 1000.0), 1, "the row's value");
        assert_eq!(start_of(&v, None, None, 790.0), 2, "Windows' peak");
        assert_eq!(start_of(&v, Some(9), None, 790.0), 3, "within the values");
    }

    #[test]
    fn a_step_stops_at_the_ends() {
        assert_eq!(stepped(0, 5, false), 0);
        assert_eq!(stepped(0, 5, true), 1);
        assert_eq!(stepped(4, 5, true), 4);
        assert_eq!(stepped(3, 5, false), 2);
        assert_eq!(stepped(0, 0, true), 0);
    }

    #[test]
    fn numbers_of_nits_are_written_as_the_card_shows_them() {
        let _g = crate::settings::test_globals();
        clancy_core::i18n::set_language(Some("en"));
        assert_eq!(nits_text(1015.4), "1015 nits");
        assert_eq!(nits_text(0.005), "0.005 nits");
        assert_eq!(nits_text(0.0461), "0.046 nits");
        assert_eq!(nits_text(1.0), "1 nits");
        assert_eq!(nits_text(2.5), "2.5 nits");
        clancy_core::i18n::set_language(None);
    }

    /// The keys move the value by the row's own choices and stop at its ends; X goes back to the
    /// start; A goes on, Y back; the black step has nothing to move.
    #[test]
    fn the_keys_step_through_the_rows_values() {
        let _g = crate::settings::test_globals();
        let mut s = a_state();
        opened(&mut s, Some(1015.0));
        let at_1000 = choice(&s, PEAK_KEY, 1000.0);
        assert_eq!(cal(&s).peak.at, at_1000, "Windows' peak, as the nearest value");
        act(&mut s, RIGHT);
        assert_eq!(value(&s, cal(&s).peak), 1100.0);
        act(&mut s, NEXT_PAGE);
        act(&mut s, UP);
        assert_eq!(value(&s, cal(&s).peak), 1300.0);
        act(&mut s, LEFT);
        act(&mut s, PREV_PAGE);
        act(&mut s, DOWN);
        assert_eq!(value(&s, cal(&s).peak), 1000.0);
        for _ in 0..100 {
            act(&mut s, LEFT);
        }
        assert_eq!(cal(&s).peak.at, 0, "stops at the lowest");
        act(&mut s, RESET);
        assert_eq!(cal(&s).peak.at, at_1000, "back to the start");
        act(&mut s, CONFIRM);
        assert_eq!(cal(&s).step, Step::PaperWhite);
        assert_eq!(value(&s, cal(&s).white), 150.0, "the layer's paper white");
        act(&mut s, RIGHT);
        assert_eq!(value(&s, cal(&s).white), 160.0);
        act(&mut s, RESET_ALL);
        assert_eq!(cal(&s).step, Step::Peak);
        act(&mut s, RESET_ALL);
        assert_eq!(cal(&s).step, Step::Peak, "no step before the first");
        act(&mut s, CONFIRM);
        act(&mut s, CONFIRM);
        assert_eq!(cal(&s).step, Step::Black);
        let before = (cal(&s).peak, cal(&s).white);
        act(&mut s, RIGHT | LEFT | RESET);
        assert_eq!((cal(&s).peak, cal(&s).white), before, "nothing moves in the black step");
    }

    /// Finished, only the rows moved are written, to the same rows as F10's; the paper white is
    /// the one tried while it showed.
    #[test]
    fn finishing_writes_the_rows_moved_and_only_those() {
        let _g = crate::settings::test_globals();
        let mut s = a_state();
        opened(&mut s, Some(1015.0));
        act(&mut s, CONFIRM);
        act(&mut s, RIGHT);
        act(&mut s, RIGHT);
        let tried = value(&s, cal(&s).white);
        assert_eq!(clancy_gpu::hdr::paper_white(), tried as f32, "shown while it is tried");
        act(&mut s, CONFIRM);
        act(&mut s, CONFIRM);
        assert!(s.menu.look.hdrcal.is_none());
        let (peak, white) = (opt(&s, PEAK_KEY), opt(&s, WHITE_KEY));
        assert_eq!(s.opts[peak].wanted, None, "the peak was not moved: the display's own is kept");
        assert_eq!(s.opts[white].wanted, Some(choice(&s, WHITE_KEY, 175.0)));
        assert_eq!(clancy_gpu::hdr::paper_white(), 175.0);
        assert!(s.menu.note.as_deref().is_some_and(|n| n.contains("175")), "{:?}", s.menu.note);
        clancy_gpu::hdr::ask_paper_white(None);
    }

    /// Cancelled by B, the cross, or the menu closing, nothing is written and the paper white
    /// goes back to the row's.
    #[test]
    fn cancelling_writes_nothing_and_puts_the_paper_white_back() {
        let _g = crate::settings::test_globals();
        for how in 0..3 {
            let mut s = a_state();
            let white = opt(&s, WHITE_KEY);
            s.opts[white].wanted = Some(choice(&s, WHITE_KEY, 203.0));
            s.opts[white].running = s.opts[white].wanted;
            clancy_gpu::hdr::ask_paper_white(Some(203.0));
            opened(&mut s, None);
            assert_eq!(value(&s, cal(&s).peak), 1000.0, "no peak from Windows: the layer's");
            assert_eq!(value(&s, cal(&s).white), 203.0, "the row's value");
            act(&mut s, RIGHT);
            act(&mut s, CONFIRM);
            act(&mut s, RIGHT);
            assert_eq!(clancy_gpu::hdr::paper_white(), 220.0);
            match how {
                0 => act(&mut s, BACK),
                1 => assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Close))),
                _ => close(&mut s),
            }
            assert!(s.menu.look.hdrcal.is_none());
            assert_eq!(s.opts[white].wanted, Some(choice(&s, WHITE_KEY, 203.0)), "how {how}");
            assert_eq!(s.opts[opt(&s, PEAK_KEY)].wanted, None);
            assert_eq!(clancy_gpu::hdr::paper_white(), 203.0, "how {how}");
        }
        clancy_gpu::hdr::ask_paper_white(None);
    }

    /// A row a variable fixes starts at the variable's value, does not move and is not written.
    #[test]
    fn a_row_a_variable_fixes_is_shown_and_not_written() {
        let _g = crate::settings::test_globals();
        let mut s = a_state();
        let peak = opt(&s, PEAK_KEY);
        s.opts[peak].env = Some(("1420".into(), 1420.0));
        opened(&mut s, Some(600.0));
        assert!(cal(&s).peak.fixed);
        assert_eq!(value(&s, cal(&s).peak), 1420.0, "the variable's own number");
        act(&mut s, RIGHT);
        assert_eq!(value(&s, cal(&s).peak), 1420.0);
        let screen = screen_of(&s, cal(&s));
        assert!(!screen.lower && !screen.raise);
        assert!(screen.words.note.as_deref().is_some_and(|n| n.contains("CLANCY_HDR_MAX_NITS")), "{:?}", screen.words.note);
        assert!(screen.words.buttons[0].0.is_empty() && screen.words.buttons[1].0.is_empty(), "nothing to adjust");
        act(&mut s, CONFIRM);
        act(&mut s, CONFIRM);
        act(&mut s, CONFIRM);
        assert_eq!(s.opts[peak].wanted, None);
        clancy_gpu::hdr::ask_paper_white(None);
    }

    /// The mouse: the arrows and the wheel move the value, a step's tag goes to it, the keys at
    /// the foot do what their keys do.
    #[test]
    fn the_mouse_moves_the_value_and_turns_the_steps() {
        let _g = crate::settings::test_globals();
        let mut s = a_state();
        opened(&mut s, Some(1015.0));
        let start = cal(&s).peak.at;
        assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Raise)));
        assert!(on_mouse(&mut s, Mouse::Wheel(120), None));
        assert_eq!(cal(&s).peak.at, start + 2);
        assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Lower)));
        assert!(on_mouse(&mut s, Mouse::Wheel(-240), None));
        assert_eq!(cal(&s).peak.at, start);
        assert!(!on_mouse(&mut s, Mouse::Move, Some(Hit::Raise)));
        assert!(!on_mouse(&mut s, Mouse::Click, Some(Hit::Card)));
        assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Step(2))));
        assert_eq!(cal(&s).step, Step::Black);
        assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Button(2))));
        assert_eq!(cal(&s).step, Step::PaperWhite);
        assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Button(3))));
        assert_eq!(cal(&s).step, Step::Black);
        assert!(on_mouse(&mut s, Mouse::Click, Some(Hit::Button(4))));
        assert!(s.menu.look.hdrcal.is_none());
        clancy_gpu::hdr::ask_paper_white(None);
    }

    /// The screen says each step's value, what Windows reports and the keys; the first step has no
    /// step before it, the last finishes.
    #[test]
    fn the_screen_says_the_value_windows_and_the_keys() {
        let _g = crate::settings::test_globals();
        clancy_core::i18n::set_language(Some("en"));
        let mut s = a_state();
        opened(&mut s, Some(1015.0));
        let peak = screen_of(&s, cal(&s));
        assert_eq!((peak.step, peak.nits), (Step::Peak, 1000.0));
        assert_eq!(peak.words.value, "1000 nits");
        assert!(peak.words.facts.iter().any(|f| f.contains("1015")), "{:?}", peak.words.facts);
        assert!(peak.words.facts.iter().any(|f| f.contains("0.05")), "{:?}", peak.words.facts);
        assert!(peak.words.buttons[2].0.is_empty(), "no step before the first");
        assert_eq!(peak.words.buttons[3].0, t("look.hdrcal.key.next"));
        act(&mut s, CONFIRM);
        let white = screen_of(&s, cal(&s));
        assert_eq!((white.step, white.nits, white.peak), (Step::PaperWhite, 150.0, 1000.0));
        act(&mut s, CONFIRM);
        let black = screen_of(&s, cal(&s));
        assert_eq!(black.step, Step::Black);
        assert!(black.words.value.contains("0.005") && black.words.value.contains(" · 1 "), "{}", black.words.value);
        assert_eq!(black.words.buttons[3].0, t("look.hdrcal.key.done"));
        assert!(!black.lower && !black.raise);
        clancy_core::i18n::set_language(None);
        clancy_gpu::hdr::ask_paper_white(None);
    }

    /// The calibration's screens as pictures, painted by the game's code with the menu's own words,
    /// into `CLANCY_HDRCAL_PREVIEW` (nothing without it). An SDR picture cannot show HDR: each is
    /// written as the PQ signal (`-signal`) and as a display would show it brought down to SDR
    /// (`-tonemapped`); see `clancy_gpu::overlay::hdrcal::Preview`.
    #[test]
    #[ignore = "writes pictures to look at: CLANCY_HDRCAL_PREVIEW=<folder> cargo test --release -p clancy-hle hdrcal_preview -- --ignored"]
    fn hdrcal_preview() {
        let _g = crate::settings::test_globals();
        use clancy_gpu::overlay::hdrcal::{Preview, preview_png};
        let Some(dir) = std::env::var_os("CLANCY_HDRCAL_PREVIEW") else { return };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("the folder");
        for lang in ["pt-BR", "en", "de", "es", "fr", "it", "pl", "ru", "tr", "zh-CN", "zh-TW"] {
            clancy_core::i18n::set_language(Some(lang));
            let sizes: &[(u32, u32)] = if lang == "pt-BR" { &[(1920, 1080), (1280, 720), (3840, 2160)] } else { &[(1920, 1080)] };
            for &(w, h) in sizes {
                let mut s = a_state();
                opened(&mut s, Some(1015.0));
                // The peak tried at three values against a display that clips at 1000 nits: the
                // mark is seen under it and lost at it.
                for (tag, steps) in [("a-under", -4i32), ("b-at", 0), ("c-over", 2)] {
                    let mut c = s.menu.look.hdrcal.take().unwrap();
                    c.step = Step::Peak;
                    c.peak.at = (c.peak.start as i32 + steps).max(0) as usize;
                    s.menu.look.hdrcal = Some(c);
                    let screen = screen_of(&s, cal(&s));
                    let name = format!("peak-{tag}-{lang}-{w}x{h}");
                    std::fs::write(dir.join(format!("{name}-tonemapped.png")), preview_png(&screen, (w, h), 150.0, Preview::Display { clip: 1000.0, white: 1000.0 }, None)).unwrap();
                    if tag == "b-at" {
                        std::fs::write(dir.join(format!("{name}-signal.png")), preview_png(&screen, (w, h), 150.0, Preview::Signal, None)).unwrap();
                    }
                }
                let mut c = s.menu.look.hdrcal.take().unwrap();
                c.peak.at = c.peak.start;
                c.step = Step::PaperWhite;
                s.menu.look.hdrcal = Some(c);
                for (tag, steps) in [("150", 0i32), ("250", 6)] {
                    let mut c = s.menu.look.hdrcal.take().unwrap();
                    c.white.at = (c.white.start as i32 + steps) as usize;
                    s.menu.look.hdrcal = Some(c);
                    let screen = screen_of(&s, cal(&s));
                    let pw = screen.nits;
                    assert_eq!(tag, format!("{pw}"), "the picture's name is its paper white");
                    let name = format!("paperwhite-{tag}-{lang}-{w}x{h}");
                    std::fs::write(dir.join(format!("{name}-tonemapped.png")), preview_png(&screen, (w, h), pw, Preview::Display { clip: 1000.0, white: 400.0 }, None)).unwrap();
                    std::fs::write(dir.join(format!("{name}-signal.png")), preview_png(&screen, (w, h), pw, Preview::Signal, None)).unwrap();
                }
                let mut c = s.menu.look.hdrcal.take().unwrap();
                c.white.at = c.white.start;
                c.step = Step::Black;
                s.menu.look.hdrcal = Some(c);
                let screen = screen_of(&s, cal(&s));
                let name = format!("black-{lang}-{w}x{h}");
                std::fs::write(dir.join(format!("{name}-tonemapped.png")), preview_png(&screen, (w, h), 150.0, Preview::Display { clip: 1000.0, white: 1.5 }, None)).unwrap();
                std::fs::write(dir.join(format!("{name}-signal.png")), preview_png(&screen, (w, h), 150.0, Preview::Signal, None)).unwrap();
            }
        }
        // A 16:9 buffer on a 21:9 window (3440x1440), as the window shows it: the patterns and the
        // card keep their shape.
        clancy_core::i18n::set_language(Some("pt-BR"));
        let (buffer, window) = ((2560, 1440), (3440, 1440));
        let mut s = a_state();
        opened(&mut s, Some(1015.0));
        for step in [Step::Peak, Step::PaperWhite, Step::Black] {
            let mut c = s.menu.look.hdrcal.take().unwrap();
            c.step = step;
            s.menu.look.hdrcal = Some(c);
            let screen = screen_of(&s, cal(&s));
            let (tag, white) = match step {
                Step::Peak => ("peak-b-at", 1000.0),
                Step::PaperWhite => ("paperwhite-150", 400.0),
                Step::Black => ("black", 1.5),
            };
            let name = format!("{tag}-pt-BR-2560x1440-em-3440x1440");
            let png = preview_png(&screen, buffer, 150.0, Preview::Display { clip: 1000.0, white }, Some(window));
            std::fs::write(dir.join(format!("{name}-tonemapped.png")), png).unwrap();
        }
        clancy_core::i18n::set_language(None);
        clancy_gpu::hdr::ask_paper_white(None);
    }
}
