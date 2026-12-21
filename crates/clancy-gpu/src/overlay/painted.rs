//! The small performance panel, painted: the frame thread only records frame times ([`frame`]); a
//! thread of its own paints the panel twice a second (GDI, Windows' own fonts) into a picture the
//! overlay blends over the output: a small card like the medium one's top (`painted/small.rs`). The drawing is the author's own, ported from his panels for
//! VIctory and Darner (`painted/*`).
//!
//! The medium panel is painted the same way ([`medium`], `painted/medium.rs`): the frame thread
//! takes its figures four times a second (`perf`) and hands them to a thread of the card's own,
//! which paints the card and shows it.

mod canvas;
mod medium;
pub mod menu;
pub(crate) mod notice;
mod paint;
mod small;
pub(crate) mod warning;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use paint::Snapshot;

/// How often the panel is painted anew.
const EVERY: Duration = Duration::from_millis(500);
/// What the 1 % low is of.
const MINUTE_MS: f64 = 60_000.0;
/// After the panel opens, frames are not counted for this long (the first frames after a load or
/// a switch are not the game's usual ones).
const WARM_MS: f64 = 2000.0;
/// The shortest while a rate is figured over.
const MIN_RATE_MS: f64 = 100.0;

/// The frames recorded while the panel shows.
struct Recorder {
    start: Instant,
    /// The last minute's counted frames: when each ended (ms since `start`) and its time.
    minute: VecDeque<(f64, f32)>,
    /// The presents' count and the time at the last paint, and the title's frames since.
    counts: (u64, f64, u32),
    last_paint: f64,
    /// When the last frame was noted.
    last_frame: Option<Instant>,
    to_paint: Sender<Snapshot>,
}

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

/// One of the title's frames reached the host's present, while the small panel shows.
pub(super) fn frame(presents: u64) {
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    // The size is read again under the lock that hiding the panel takes: a present that read it
    // before F9 turned the panel off must not make a record (and a thread) anew.
    if super::perf::size() != super::perf::Size::Small {
        return;
    }
    let r = held.get_or_insert_with(|| Recorder {
        start: Instant::now(),
        minute: VecDeque::new(),
        counts: (presents, 0.0, 0),
        last_paint: -1e9,
        last_frame: None,
        to_paint: painter(),
    });
    let at = Instant::now();
    let now = at.duration_since(r.start).as_secs_f64() * 1000.0;
    // (The time since the last frame: none at the first.)
    let ms = r
        .last_frame
        .replace(at)
        .map_or(0.0, |last| at.duration_since(last).as_secs_f32() * 1000.0);
    r.counts.2 += 1;
    if ms > 0.0 && now >= WARM_MS {
        r.minute.push_back((now, ms));
        while r.minute.front().is_some_and(|f| now - f.0 > MINUTE_MS) {
            r.minute.pop_front();
        }
    }
    // (Not at the first frames: a rate over a few milliseconds is not one.)
    if now - r.last_paint < EVERY.as_secs_f64() * 1000.0 || now - r.counts.1 < MIN_RATE_MS {
        return;
    }
    r.last_paint = now;
    let snapshot = r.snapshot(now, presents);
    let _ = r.to_paint.send(snapshot);
}

/// F9 or the menu changed the panel's size to `size`: the record goes with the panel, and the
/// card's painter with the medium one.
pub(super) fn sized(size: super::perf::Size) {
    // Under the record's and the card's locks, with the painting threads' showing their pictures:
    // what they paint for the size left is not shown after this.
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let mut card = MEDIUM.lock().unwrap_or_else(|e| e.into_inner());
    if size != super::perf::Size::Small {
        *held = None;
    }
    if size != super::perf::Size::Medium {
        *card = None;
    }
    if size == super::perf::Size::Off {
        super::hide_corner();
    }
}

/// The medium panel's painter while the card shows: its number (one more for each painter
/// started) and the way figures reach it. Taken off when the panel changes size: its thread ends.
static MEDIUM: Mutex<Option<(u64, Sender<super::perf::Figures>)>> = Mutex::new(None);

/// The medium panel's figures of the moment, for its card: painted on the card's thread (started
/// at the first). Called on the frame thread under the sampler's lock.
pub(super) fn medium(figures: super::perf::Figures) {
    static STARTED: AtomicU64 = AtomicU64::new(0);
    let mut held = MEDIUM.lock().unwrap_or_else(|e| e.into_inner());
    if super::perf::size() != super::perf::Size::Medium {
        return;
    }
    let (_, to) = held.get_or_insert_with(|| {
        let number = STARTED.fetch_add(1, Ordering::Relaxed) + 1;
        let (to, from) = std::sync::mpsc::channel::<super::perf::Figures>();
        let _ = std::thread::Builder::new()
            .name("clancy-perf-card".into())
            .spawn(move || card_loop(number, from));
        (number, to)
    });
    let _ = to.send(figures);
}

/// The card's thread: paints the newest figures it was given and shows the card while its painter
/// is still the medium panel's.
fn card_loop(number: u64, from: Receiver<super::perf::Figures>) {
    // The widest the card was while it shows: it does not narrow as a row comes and goes.
    let mut widest = 0.0f32;
    let ours = || {
        MEDIUM.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.0 == number)
    };
    while let Ok(mut f) = from.recv() {
        // Only the newest.
        while let Ok(newer) = from.try_recv() {
            f = newer;
        }
        if !ours() {
            continue;
        }
        let canvas = medium::paint(&f, output().1, &mut widest);
        let ready = super::ready(canvas.w, canvas.h, straight(&canvas.px), output(), None);
        // Under the card's lock, which a change of size takes: a card made as the panel is hidden
        // is not shown after.
        let held = MEDIUM.lock().unwrap_or_else(|e| e.into_inner());
        if held.as_ref().is_some_and(|m| m.0 == number) && super::perf::size() == super::perf::Size::Medium {
            super::show_ready_in_corner(ready);
        }
    }
}

impl Recorder {
    fn snapshot(&mut self, now: f64, presents: u64) -> Snapshot {
        // Rates over the last paint's while.
        let (presents0, at0, frames) = self.counts;
        let secs = ((now - at0) / 1000.0).max(0.001);
        let title = f64::from(frames) / secs;
        let screen = (presents - presents0) as f64 / secs;
        self.counts = (presents, now, 0);
        let lows = super::perf::frame_lows(self.minute.iter().map(|f| f.1));
        let (times, _, amd, streamline) = super::perf::generation();
        let (_, height) = output();
        Snapshot {
            playtime: super::perf::playtime_line(),
            fps: title,
            frame_ms: if title > 0.0 { 1000.0 / title } else { 0.0 },
            low1_fps: lows.map_or(0.0, |[ms, _, _]| 1000.0 / f64::from(ms)),
            generation: (times, amd),
            // (Through Streamline our presents are the title's: the generated ones are its own.)
            screen_fps: if times > 1 && streamline {
                title * f64::from(times)
            } else if times > 1 {
                screen
            } else {
                title
            },
            counted: lows.is_some(),
            // (For the line under the figures: copied twice a second, a few hundred bytes.)
            times: self.minute.range(self.minute.len().saturating_sub(small::FRAMES)..).map(|f| f.1).collect(),
            height,
        }
    }
}

/// The output the panels were last drawn on (a screen 1920 by 1080 before any was).
fn output() -> (u32, u32) {
    super::output().unwrap_or((1920, 1080))
}

/// Starts the painting thread; it ends when the recorder (the sender) goes.
fn painter() -> Sender<Snapshot> {
    let (to, from) = std::sync::mpsc::channel::<Snapshot>();
    let _ = std::thread::Builder::new()
        .name("clancy-perf-panel".into())
        .spawn(move || paint_loop(from));
    to
}

fn paint_loop(from: Receiver<Snapshot>) {
    // The widest the card was while it shows, with its detail hidden and shown: it does not narrow
    // as a figure loses a digit or frame generation stops.
    let mut widest = [0.0f32; 2];
    while let Ok(mut s) = from.recv() {
        // Only the newest.
        while let Ok(newer) = from.try_recv() {
            s = newer;
        }
        if RECORDER.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            continue;
        }
        let canvas = small::paint(&s, s.height, &mut widest);
        let ready = super::ready(canvas.w, canvas.h, straight(&canvas.px), output(), None);
        // Under the record's lock, which a change of size takes: a picture made as the panel is
        // hidden is not shown after.
        let held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() && super::perf::size() == super::perf::Size::Small {
            super::show_ready_in_corner(ready);
        }
    }
}

/// The background's colour gradient under a premultiplied picture `w` wide, `strength(x, y)` (0 to
/// 1) at each pixel.
fn shade(px: &mut [u8], w: u32, strength: impl Fn(usize, usize) -> f32) {
    // The colour chosen in the menu, at the picture's corners (top left, top right, bottom left,
    // bottom right).
    let colour = super::panels::background();
    let rows = px.len() / (w as usize * 4).max(1);
    // The colour along the top and the bottom edges, once for each column.
    let edges: Vec<([f32; 3], [f32; 3])> = (0..w as usize)
        .map(|x| {
            let fx = x as f32 / w.max(2).saturating_sub(1) as f32;
            (
                std::array::from_fn(|i| colour[0][i] + (colour[1][i] - colour[0][i]) * fx),
                std::array::from_fn(|i| colour[2][i] + (colour[3][i] - colour[2][i]) * fx),
            )
        })
        .collect();
    for (y, row) in px.chunks_exact_mut((w * 4) as usize).enumerate() {
        let fy = y as f32 / rows.max(2).saturating_sub(1) as f32;
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let s = strength(x, y).clamp(0.0, 1.0);
            if s <= 0.0 {
                continue;
            }
            let a = f32::from(p[3]) / 255.0;
            let under = s * (1.0 - a);
            let (top, bottom) = &edges[x];
            for i in 0..3 {
                let at = top[i] + (bottom[i] - top[i]) * fy;
                // (Rounded by adding a half: `round` is a call where the processor has no
                // instruction for it, at every pixel of the panel.)
                p[i] = (f32::from(p[i]) + under * at + 0.5).min(255.0) as u8;
            }
            p[3] = ((a + under) * 255.0 + 0.5).min(255.0) as u8;
        }
    }
}

/// 2^32 / a, rounded up, for each alpha `a` (0 for none): a division by `a` of a number under
/// 2^16 is a multiplication by it and a shift, and gives the same.
const RECIPROCALS: [u64; 256] = {
    let mut t = [0u64; 256];
    let mut a = 1;
    while a < 256 {
        t[a] = (1u64 << 32).div_ceil(a as u64);
        a += 1;
    }
    t
};

/// Premultiplied RGBA bytes as straight-alpha pixels.
fn straight(px: &[u8]) -> Vec<[u8; 4]> {
    px.chunks_exact(4)
        .map(|p| {
            let a = p[3];
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                // (c * 255 + a / 2) / a, without three divisions at each of the panel's pixels.
                let by = RECIPROCALS[usize::from(a)];
                let un = |c: u8| (((u64::from(c) * 255 + u64::from(a) / 2) * by) >> 32).min(255) as u8;
                [un(p[0]), un(p[1]), un(p[2]), a]
            }
        })
        .collect()
}

/// `card` over a picture like a game's (a bright sky, a dark ground) `w` by `h`, in its corner: the
/// panels' previews.
#[cfg(test)]
fn over_a_scene(w: u32, h: u32, card: &canvas::Canvas) -> Vec<[u8; 3]> {
    let at = super::panels::place((card.w, card.h), (w, h), (14 * h).div_ceil(941));
    let mut px = a_scene(w, h);
    lay_over(&mut px, w, h, (card.w, card.h, &straight(&card.px)), at);
    px
}

/// A picture like a game's (a bright sky, a dark ground) `w` by `h`: the cards' previews.
fn a_scene(w: u32, h: u32) -> Vec<[u8; 3]> {
    use medium::mix;
    (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            if y < 0.55 {
                let t = y / 0.55;
                mix([120, 170, 225], [250, 214, 170], t + 0.15 * (x * 9.0).sin())
            } else {
                let t = (y - 0.55) / 0.45;
                mix([92, 84, 70], [28, 30, 26], t + 0.1 * (x * 23.0).sin())
            }
        })
        .collect()
}

/// A picture `(cw, ch, shown)` (straight alpha) blended over `px` (`w` by `h`) with its corner at
/// `(x0, y0)`, as the overlay's pass does.
fn lay_over(px: &mut [[u8; 3]], w: u32, h: u32, (cw, ch, shown): (u32, u32, &[[u8; 4]]), (x0, y0): (u32, u32)) {
    for y in 0..ch.min(h - y0) {
        for x in 0..cw.min(w - x0) {
            let [r, g, b, a] = shown[(y * cw + x) as usize];
            let d = &mut px[((y0 + y) * w + x0 + x) as usize];
            let blend = |o: u8, c: u8| ((u32::from(c) * u32::from(a) + u32::from(o) * (255 - u32::from(a))) / 255) as u8;
            *d = [blend(d[0], r), blend(d[1], g), blend(d[2], b)];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorder with `frames` counted frames in its last minute, as 10 ms ones.
    fn recorder_with(frames: usize) -> Recorder {
        let (to_paint, _) = std::sync::mpsc::channel();
        Recorder {
            start: Instant::now(),
            minute: (0..frames).map(|i| (i as f64, 10.0)).collect(),
            counts: (0, 0.0, 0),
            last_paint: -1e9,
            last_frame: None,
            to_paint,
        }
    }

    /// Straight alpha by the reciprocals is what the division gives, for every colour and alpha.
    #[test]
    fn straight_alpha_is_the_division() {
        for a in 1..=255u8 {
            for c in 0..=a {
                let wanted = ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                assert_eq!(straight(&[c, c, c, a])[0], [wanted, wanted, wanted, a], "{c} {a}");
            }
        }
    }

    /// The 1 % low is shown from 100 frames and includes the whole slow tail.
    #[test]
    fn low_needs_enough_frames() {
        assert!(!recorder_with(0).snapshot(1000.0, 0).counted);
        assert!(!recorder_with(1).snapshot(1000.0, 0).counted);
        assert!(!recorder_with(99).snapshot(1000.0, 0).counted);
        assert!(recorder_with(100).snapshot(1000.0, 0).counted);
        let mut r = recorder_with(200);
        r.minute[0].1 = 90.0;
        assert_eq!(r.snapshot(2000.0, 0).low1_fps, 20.0);
    }

    /// The settings menu's card and the pipelines' progress card over a scene, at the screens'
    /// sizes, painted by the code the game paints them with: the menu with a row picked and
    /// another under the pointer, with a list of values open, with the reset question, in a
    /// larger text, and the progress loading and compiling. Written as PNG files into the folder
    /// `CLANCY_OVERLAY_PREVIEW` names (nothing is written without it).
    #[test]
    #[ignore = "writes pictures to look at: CLANCY_OVERLAY_PREVIEW=<folder> cargo test -p clancy-gpu overlay_cards_preview -- --ignored"]
    fn overlay_cards_preview() {
        let Some(dir) = std::env::var_os("CLANCY_OVERLAY_PREVIEW") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("the folder");
        let base = menu::tests::sample();
        let mut choosing = base.clone();
        choosing.choosing = Some(2);
        let mut asking = base.clone();
        asking.ask_reset = true;
        let mut larger = base.clone();
        larger.text = 1.25;
        let mut scrolled = base.clone();
        scrolled.tab = 4;
        scrolled.picked = 25;
        scrolled.help_title = "EXPORT SETTINGS".into();
        scrolled.pad = true;
        // Each with the pointer over a part, lit as the blend pass lights it.
        let menus = [
            ("f10", &base, Some(menu::Hit::Row(8))),
            ("f10-list", &choosing, Some(menu::Hit::Choice(3))),
            ("f10-reset", &asking, Some(menu::Hit::Reset(1))),
            ("f10-text-large", &larger, Some(menu::Hit::Arrow(3, true))),
            ("f10-pad-scrolled", &scrolled, Some(menu::Hit::Tab(6))),
        ];
        for (w, h) in [(1280u32, 720u32), (1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            for (name, m, hover) in menus {
                std::fs::write(dir.join(format!("{name}-{w}x{h}.png")), menu::preview_png(m, (w, h), hover)).expect("written");
            }
            // The performance panels (F9) with the play time at their top.
            let small_card = small::paint(&small::tests::sample(true), h, &mut [0.0; 2]);
            let medium_card = medium::paint(&medium::tests::sample(), h, &mut 0.0);
            for (name, card) in [("f9-small", &small_card), ("f9-medium", &medium_card)] {
                let px: Vec<u8> = over_a_scene(w, h, card).iter().flatten().copied().collect();
                std::fs::write(dir.join(format!("{name}-{w}x{h}.png")), crate::capture::png_rgb(w, h, &px)).expect("written");
            }
            for (name, made, of, loading) in [("pipelines-compiling", 1873u64, 4210u64, false), ("pipelines-loading", 46016, 84251, true)] {
                std::fs::write(dir.join(format!("{name}-{w}x{h}.png")), notice::preview_png(made, of, loading, (w, h))).expect("written");
            }
        }
        // The progress in the languages whose letters are not Latin's or are longer.
        for lang in ["de", "ru", "pl", "zh-CN"] {
            clancy_core::i18n::set_language(Some(lang));
            for (w, h) in [(1280u32, 720u32), (1920, 1080)] {
                std::fs::write(dir.join(format!("pipelines-compiling-{lang}-{w}x{h}.png")), notice::preview_png(1873, 4210, false, (w, h)))
                    .expect("written");
            }
        }
        clancy_core::i18n::set_language(None);
    }

    /// The performance warnings' cards over a scene, painted by the code the game paints them
    /// with: each warning alone, and the card memory's under the pipelines' progress, in English
    /// and Brazilian Portuguese (and German and Chinese, the longest and the other letters), at
    /// 1280x720 and 1920x1080 (and 3840x2160 in English). Written as PNG files into the folder
    /// `CLANCY_WARNINGS_PREVIEW` names (nothing is written without it); the time to paint a card
    /// printed (`--nocapture`).
    #[test]
    #[ignore = "writes pictures to look at: CLANCY_WARNINGS_PREVIEW=<folder> cargo test --release -p clancy-gpu warnings_preview -- --ignored --nocapture"]
    fn warnings_preview() {
        let Some(dir) = std::env::var_os("CLANCY_WARNINGS_PREVIEW") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("the folder");
        for lang in ["en", "pt-BR", "de", "zh-CN"] {
            clancy_core::i18n::set_language(Some(lang));
            let sizes: &[(u32, u32)] = if lang == "en" { &[(1280, 720), (1920, 1080), (3840, 2160)] } else { &[(1280, 720), (1920, 1080)] };
            for &(w, h) in sizes {
                for (name, kind, sample) in super::super::warnings::preview_cards() {
                    let words = super::super::warnings::words(kind, &sample);
                    let png = warning::preview_png(&words, None, (w, h));
                    std::fs::write(dir.join(format!("{name}-{lang}-{w}x{h}.png")), png).expect("written");
                    if name == "vram-full" {
                        let png = warning::preview_png(&words, Some((1873, 4210)), (w, h));
                        std::fs::write(dir.join(format!("{name}-under-pipelines-{lang}-{w}x{h}.png")), png).expect("written");
                    }
                }
            }
        }
        clancy_core::i18n::set_language(Some("en"));
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let cards = super::super::warnings::preview_cards();
            let words = super::super::warnings::words(cards[0].1, &cards[0].2);
            let mut times: Vec<f64> = (0..15)
                .map(|_| {
                    let t = Instant::now();
                    let c = warning::paint(&words, h);
                    std::hint::black_box(straight(&c.px));
                    t.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            let c = warning::paint(&words, h);
            println!("{w}x{h}: a warning's card {:.2} ms to paint (median of 15), {}x{} px blended", times[7], c.w, c.h);
        }
        clancy_core::i18n::set_language(None);
    }

    /// The play time is the performance panels' (F9), at their top, and no longer the settings
    /// menu's (F10): the small and medium cards show it, the menu's card paints the same with it
    /// known or not.
    #[test]
    fn the_play_time_is_on_the_f9_cards_and_not_on_the_f10_card() {
        let with = small::tests::sample(false);
        let without = Snapshot { playtime: None, ..with.clone() };
        let (a, b) = (small::paint(&with, 1080, &mut [0.0; 2]), small::paint(&without, 1080, &mut [0.0; 2]));
        assert!(a.px != b.px, "the small card shows the play time");
        let figures = medium::tests::sample();
        let bare = super::super::perf::Figures { playtime: None, ..figures.clone() };
        let (a, b) = (medium::paint(&figures, 1080, &mut 0.0), medium::paint(&bare, 1080, &mut 0.0));
        assert!(a.px != b.px || a.h != b.h, "the medium card shows the play time");
        // The menu's card has no play time to show: the same pixels whatever it is.
        let m = menu::tests::sample();
        let before = menu::painted(&m, (1920, 1080)).2;
        super::super::perf::set_playtime(42, Some(1865));
        assert!(menu::painted(&m, (1920, 1080)).2 == before);
        assert_eq!(super::super::perf::playtime_text(42, Some(1865)), clancy_core::i18n::format("menu.playtime", &[&"0:42", &"31:05"]));
    }

    /// The time to paint the menu's card against the medium performance panel's (which the
    /// performance panel paints four times a second, the menu at each change), and the pixels
    /// each blends over the frame at each present; printed (`--nocapture`), and the menu's no
    /// more than three times the panel's.
    #[test]
    #[ignore = "a measure: cargo test --release -p clancy-gpu overlay_cards_cost -- --ignored --nocapture"]
    fn overlay_cards_cost() {
        fn best(mut f: impl FnMut()) -> f64 {
            f();
            (0..15)
                .map(|_| {
                    let t = Instant::now();
                    f();
                    t.elapsed().as_secs_f64() * 1000.0
                })
                .fold(f64::MAX, f64::min)
        }
        for (w, h) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
            let m = menu::tests::sample();
            let figures = medium::tests::sample();
            let mut menu_px = 0;
            let mut panel_px = 0;
            let menu_ms = best(|| {
                let (cw, ch, px, _) = menu::painted(&m, (w, h));
                menu_px = cw * ch;
                std::hint::black_box(px);
            });
            let panel_ms = best(|| {
                let c = medium::paint(&figures, h, &mut 0.0);
                panel_px = c.w * c.h;
                std::hint::black_box(straight(&c.px));
            });
            let notice_ms = best(|| {
                std::hint::black_box(straight(&notice::paint(1873, 4210, false, h).px));
            });
            let pointer_us = menu::tests::pointer_us((w, h));
            println!(
                "{w}x{h}: menu card {menu_ms:.2} ms, {menu_px} px blended; medium panel {panel_ms:.2} ms, {panel_px} px; progress {notice_ms:.2} ms; pointer light {pointer_us:.2} us, nothing painted"
            );
            assert!(menu_ms < panel_ms * 3.0, "{menu_ms} against {panel_ms}");
        }
    }

    /// The panel over a grey picture, at several screens' sizes, written where
    /// `CLANCY_PANEL_PICTURES` says (nothing is written without it).
    #[test]
    fn pictures() {
        let Some(dir) = std::env::var_os("CLANCY_PANEL_PICTURES") else {
            return;
        };
        for (w, h) in [
            (1280u32, 720u32),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (2560, 1600),
        ] {
            let s = Snapshot {
                playtime: Some(super::super::perf::playtime_text(42, Some(1865))),
                fps: 60.0,
                frame_ms: 16.7,
                low1_fps: 56.0,
                generation: (2, false),
                screen_fps: 120.0,
                counted: true,
                times: (0..small::FRAMES).map(|i| 16.7 + (i % 7) as f32 * 0.3).collect(),
                height: h,
            };
            let canvas = small::paint(&s, h, &mut [0.0; 2]);
            let shown = straight(&canvas.px);
            let mut px = vec![[70u8, 80, 90]; (w * h) as usize];
            let (x0, y0) =
                super::super::panels::place((canvas.w, canvas.h), (w, h), (14 * h).div_ceil(941));
            for y in 0..canvas.h.min(h.saturating_sub(y0)) {
                for x in 0..canvas.w.min(w.saturating_sub(x0)) {
                    let [r, g, b, a] = shown[(y * canvas.w + x) as usize];
                    let d = &mut px[((y0 + y) * w + x0 + x) as usize];
                    let mix = |o: u8, c: u8| {
                        ((u32::from(c) * u32::from(a) + u32::from(o) * (255 - u32::from(a))) / 255)
                            as u8
                    };
                    *d = [mix(d[0], r), mix(d[1], g), mix(d[2], b)];
                }
            }
            let mut out = format!("P6 {w} {h} 255\n").into_bytes();
            out.extend(px.iter().flatten());
            std::fs::write(
                std::path::Path::new(&dir).join(format!("small-{w}x{h}.ppm")),
                out,
            )
            .expect("written");
        }
    }
}
