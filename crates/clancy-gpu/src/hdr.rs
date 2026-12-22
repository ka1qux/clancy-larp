//! HDR10 presentation (`CLANCY_HDR=1`): queries the host display's HDR luminance
//! via `IDXGIOutput6::GetDesc1` for `XDisplayTryEnableHdrMode` and configures
//! the swap chain color space (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`).
//!
//! The settings' `hdr`, `hdr_paper_white` and `hdr_peak_nits` rows (F10 and
//! `settings.ini`) ask for the same things as the variables. A variable
//! wins over its row, and that is decided in one place for all three:
//! `clancy_hle::settings` gives the `ask_*` functions here the variable's
//! value where one is set, else the row's. What was asked is then taken
//! first for all three ([`hdr_wanted`], [`nits_wanted`]); the variable is
//! read here only with nothing asked (a value the settings do not take,
//! the old `DARNER_*` names).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC1, IDXGIFactory1, IDXGIOutput6, IDXGISwapChain3,
};
use windows::core::Interface;

static HDR_ACTIVE: AtomicBool = AtomicBool::new(false);

/// What the settings ask of HDR10 output: 0 nothing, 1 off, 2 on.
static HDR_ASKED: AtomicU8 = AtomicU8::new(0);
/// The paper white the settings ask for, as an `f32`'s bits; 0 nothing.
static PAPER_WHITE_ASKED: AtomicU32 = AtomicU32::new(0);
/// The peak luminance the settings ask for, as an `f32`'s bits; 0 nothing
/// (the display's own).
static MAX_NITS_ASKED: AtomicU32 = AtomicU32::new(0);

/// The settings' `hdr` row: on, off, or `None` for the layer's default
/// (the variable, else off). The swap chain's colour space is chosen once
/// ([`display_info`]), so it is for the next start.
pub fn ask_hdr(on: Option<bool>) {
    HDR_ASKED.store(
        match on {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Relaxed,
    );
}

/// The settings' `hdr_paper_white` row, in nits; `None` for the default
/// (the variable, else 150). Live: the composer reads it at every present.
pub fn ask_paper_white(nits: Option<f32>) {
    PAPER_WHITE_ASKED.store(asked_bits(nits, PAPER_WHITE_RANGE), Ordering::Relaxed);
}

/// The settings' `hdr_peak_nits` row: the peak luminance the title is told
/// the display has, which its own tone mapping aims at; `None` for the
/// display's own (the variable, else what DXGI reports). Read once
/// ([`display_info`]), so it is for the next start.
pub fn ask_max_nits(nits: Option<f32>) {
    MAX_NITS_ASKED.store(asked_bits(nits, MAX_NITS_RANGE), Ordering::Relaxed);
}

const PAPER_WHITE_RANGE: (f32, f32) = (80.0, 500.0);
const MAX_NITS_RANGE: (f32, f32) = (200.0, 10_000.0);

/// A value asked for as kept in its atomic: within `range`, 0 for none or
/// one that is not a number.
fn asked_bits(nits: Option<f32>, range: (f32, f32)) -> u32 {
    match nits {
        Some(v) if v.is_finite() => v.clamp(range.0, range.1).to_bits(),
        _ => 0,
    }
}

/// What [`asked_bits`] kept.
fn asked_nits(bits: u32) -> Option<f32> {
    (bits != 0).then(|| f32::from_bits(bits))
}

/// A number of nits: what the settings ask (the variable's value where one
/// is set, else the row's), else the variable as read here, as
/// [`hdr_wanted`] decides on and off.
fn nits_wanted(asked: Option<f32>, env: Option<f32>) -> Option<f32> {
    asked.or(env)
}

/// The peak a `CLANCY_HDR_MAX_NITS` value gives: none for one that is not a
/// number, else the number within 200..=10000.
fn env_max_nits(value: Option<&str>) -> Option<f32> {
    value
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|n| n.clamp(MAX_NITS_RANGE.0, MAX_NITS_RANGE.1))
}

/// Whether HDR10 output is on: what the settings ask (0 nothing, 1 off,
/// 2 on), else the variable (`None` unset), else `auto` ([`auto_hdr`]).
fn hdr_wanted(asked: u8, env: Option<bool>, auto: bool) -> bool {
    match asked {
        1 => false,
        2 => true,
        _ => env.unwrap_or(auto),
    }
}

/// Whether HDR10 output was opted in, by `CLANCY_HDR=1` or the settings'
/// `hdr` row, or, with neither saying, by `CLANCY_AUTO_HDR` ([`auto_hdr`]).
/// On still needs Windows HDR on the display ([`display_info`]).
pub fn hdr_enabled() -> bool {
    static ENV: OnceLock<Option<bool>> = OnceLock::new();
    let env = *ENV.get_or_init(|| {
        let values = [std::env::var("CLANCY_HDR").ok(), std::env::var("DARNER_HDR").ok()];
        env_hdr(values.iter().map(Option::as_deref))
    });
    hdr_wanted(HDR_ASKED.load(Ordering::Relaxed), env, auto_hdr())
}

/// What the HDR variables (`CLANCY_HDR`, the old `DARNER_HDR`) say: none
/// when neither is set (or set blank, as the menu's start options take it),
/// else whether one asks for HDR10 ([`asked_on`]).
fn env_hdr<'a>(values: impl Iterator<Item = Option<&'a str>>) -> Option<bool> {
    values.flatten().filter(|v| !v.trim().is_empty()).fold(None, |on, v| Some(on.unwrap_or(false) || asked_on(v)))
}

/// `CLANCY_AUTO_HDR` (`1`, `on` or `true`, any case; read once): HDR10 when
/// Windows has the display in HDR mode, wherever neither the settings' `hdr`
/// row nor `CLANCY_HDR` says on or off. Off by default; a display Windows
/// has in SDR stays SDR ([`display_info`]).
fn auto_hdr() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| auto_hdr_asked(std::env::var("CLANCY_AUTO_HDR").ok().as_deref()))
}

/// Whether the `hdr` row left at default is on, for the settings menu: `CLANCY_AUTO_HDR` asks for
/// HDR10 and Windows has the display in HDR mode, as the last read says ([`reported`], read each
/// time the menu opens), or, before one, as the swap chain was made ([`hdr_active`]). A display
/// Windows has in SDR stays SDR, so there the default is off, whatever the variable says.
pub fn default_on() -> bool {
    default_hdr(auto_hdr(), reported().map(|r| r.hdr), hdr_active())
}

/// [`default_on`] from its parts: the variable asks, what the last read says of the display (none
/// before one), and whether the swap chain presents HDR10.
fn default_hdr(auto: bool, display_in_hdr: Option<bool>, active: bool) -> bool {
    auto && display_in_hdr.unwrap_or(active)
}

/// A `CLANCY_AUTO_HDR` value: on for `1`, `on` or `true` (the spaces around
/// it left out), off for anything else or none.
fn auto_hdr_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| ["1", "on", "true"].iter().any(|on| v.trim().eq_ignore_ascii_case(on)))
}

/// Whether a `CLANCY_HDR` value asks for HDR10: `1`, the spaces around it
/// left out (a cmd line's `set CLANCY_HDR=1 && ...` leaves `1 `, which kept
/// HDR off with nothing said), as `CLANCY_HDR_PAPER_WHITE` is read.
fn asked_on(value: &str) -> bool {
    value.trim() == "1"
}

/// Whether the swap chain is currently presenting in HDR10 (PQ / BT.2020).
pub fn hdr_active() -> bool {
    HDR_ACTIVE.load(Ordering::Relaxed)
}

/// The paper white a `CLANCY_HDR_PAPER_WHITE` value gives: 150 for none or
/// one that is not a number, else the number within 80..=500.
fn env_paper_white(value: Option<&str>) -> f32 {
    value
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(150.0)
        .clamp(PAPER_WHITE_RANGE.0, PAPER_WHITE_RANGE.1)
}

/// SDR UI paper white brightness in nits on an HDR10 output: the settings'
/// `hdr_paper_white` row, else `CLANCY_HDR_PAPER_WHITE` (80..=500), else 150.
pub fn paper_white() -> f32 {
    static NITS: OnceLock<f32> = OnceLock::new();
    let env = || {
        *NITS.get_or_init(|| {
            let value = std::env::var("CLANCY_HDR_PAPER_WHITE").or_else(|_| std::env::var("DARNER_HDR_PAPER_WHITE")).ok();
            env_paper_white(value.as_deref())
        })
    };
    asked_nits(PAPER_WHITE_ASKED.load(Ordering::Relaxed)).unwrap_or_else(env)
}

fn output_name(desc: &DXGI_OUTPUT_DESC1) -> String {
    let end = desc
        .DeviceName
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(desc.DeviceName.len());
    String::from_utf16_lossy(&desc.DeviceName[..end])
}

/// Host output HDR should follow. Adapter 0 is the integrated GPU on a
/// Ryzen desktop, so the first output is often the 400-nit panel and the
/// dedicated card's display is never read.
fn output_desc() -> Option<DXGI_OUTPUT_DESC1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let pq = DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        let mut best: Option<DXGI_OUTPUT_DESC1> = None;
        let mut adapter_index = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            let mut output_index = 0u32;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                if let Ok(desc) = output.cast::<IDXGIOutput6>().and_then(|o| o.GetDesc1()) {
                    let hdr = desc.ColorSpace == pq;
                    let replace = match &best {
                        None => true,
                        Some(cur) => {
                            let cur_hdr = cur.ColorSpace == pq;
                            (hdr && !cur_hdr)
                                || (hdr == cur_hdr && desc.MaxLuminance > cur.MaxLuminance)
                        }
                    };
                    if replace {
                        best = Some(desc);
                    }
                }
                output_index += 1;
            }
            adapter_index += 1;
        }
        best
    }
}

/// One monitor as Windows has it now, for a crash report: its device name
/// (`\\.\DISPLAY1`, no model or serial), its size on the desktop, its
/// refresh rate, whether Windows shows it in HDR and its peak brightness.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputFacts {
    pub device: String,
    pub width: i32,
    pub height: i32,
    pub refresh_hz: Option<u32>,
    pub hdr: bool,
    pub max_nits: f32,
}

/// Every monitor of every adapter, as [`OutputFacts`], in DXGI's order (a
/// monitor that two adapters list is said once).
pub fn outputs() -> Vec<OutputFacts> {
    let mut found: Vec<OutputFacts> = Vec::new();
    // SAFETY: plain DXGI queries that fill our structures.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return found };
        let mut adapter_index = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            let mut output_index = 0u32;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                if let Ok(desc) = output.cast::<IDXGIOutput6>().and_then(|o| o.GetDesc1()) {
                    let device = output_name(&desc);
                    let r = desc.DesktopCoordinates;
                    if !found.iter().any(|f| f.device == device) {
                        found.push(OutputFacts {
                            refresh_hz: crate::monitor::refresh_hz(&device),
                            device,
                            width: r.right - r.left,
                            height: r.bottom - r.top,
                            hdr: desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                            max_nits: desc.MaxLuminance,
                        });
                    }
                }
                output_index += 1;
            }
            adapter_index += 1;
        }
    }
    found
}

/// What Windows says of the display HDR goes to ([`output_desc`]): whether it has the display in
/// HDR mode, and the luminance it gives for it in nits (none where it gives no usable number).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reported {
    pub hdr: bool,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub max_full: Option<f32>,
}

/// [`Reported`] from an output's description: a number only where it is one Windows really gave
/// (a display with no luminance in its EDID reads 0).
fn reported_of(color_space_pq: bool, min: f32, max: f32, max_full: f32) -> Reported {
    let given = |v: f32, least: f32| (v.is_finite() && v > least).then_some(v);
    Reported { hdr: color_space_pq, min: given(min, 0.0), max: given(max, 100.0), max_full: given(max_full, 100.0) }
}

/// The last [`Reported`] read by the display's reader thread (none before the first read, or if
/// DXGI could not be asked), and how many reads have ended.
static REPORTED: std::sync::Mutex<Option<Reported>> = std::sync::Mutex::new(None);
static REPORTED_READS: AtomicU64 = AtomicU64::new(0);
/// The way to the reader thread: `None` asks for one read, `Some(on)` starts or stops reading
/// every [`WATCH_EVERY`] (and reads once when it starts).
static READER: std::sync::Mutex<Option<std::sync::mpsc::Sender<Option<bool>>>> = std::sync::Mutex::new(None);
/// How often the display is read while watched (the HDR calibration shows).
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// What Windows said of the display HDR goes to at the last read ([`read_reported`]), for the
/// settings' HDR calibration. It never asks DXGI itself (enumerating the adapters and outputs
/// takes 1 to 17 ms): none before a read has ended, or if DXGI could not be asked.
pub fn reported() -> Option<Reported> {
    *REPORTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many reads of the display have ended: one more means [`reported`] may have changed.
pub fn reported_reads() -> u64 {
    REPORTED_READS.load(Ordering::Acquire)
}

/// Reads the display again on a thread of its own (the settings menu opens): [`reported`] and
/// [`reported_reads`] change when it ends.
pub fn read_reported() {
    ask_reader(None);
}

/// Reads the display every second while `on` (the HDR calibration shows: Windows' HDR switch can
/// be turned off meanwhile), on the reader's thread; once at once when it starts.
pub fn watch_reported(on: bool) {
    ask_reader(Some(on));
}

fn ask_reader(ask: Option<bool>) {
    let mut to = READER.lock().unwrap_or_else(|e| e.into_inner());
    if to.is_none() && ask == Some(false) {
        return;
    }
    let sender = to.get_or_insert_with(|| {
        let (to, from) = std::sync::mpsc::channel::<Option<bool>>();
        let _ = std::thread::Builder::new().name("clancy-hdr-display".into()).spawn(move || reader(from));
        to
    });
    if sender.send(ask).is_err() {
        // The thread is gone (it panicked or did not start): one more at the next ask.
        *to = None;
    }
}

/// Whether a message to the reader asks it to read (all but a stop).
fn reads_on(ask: Option<bool>) -> bool {
    ask != Some(false)
}

/// The reader's thread: never joined; it waits for the next ask (or the next second while
/// watching) and ends with the process.
fn reader(from: std::sync::mpsc::Receiver<Option<bool>>) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut watching = false;
    loop {
        let got = if watching { from.recv_timeout(WATCH_EVERY) } else { from.recv().map_err(|_| RecvTimeoutError::Disconnected) };
        let mut read = match got {
            Ok(ask) => {
                watching = ask.unwrap_or(watching);
                reads_on(ask)
            }
            Err(RecvTimeoutError::Timeout) => true,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Ok(ask) = from.try_recv() {
            watching = ask.unwrap_or(watching);
            read |= reads_on(ask);
        }
        if !read {
            continue;
        }
        let r = output_desc().map(|d| {
            reported_of(d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, d.MinLuminance, d.MaxLuminance, d.MaxFullFrameLuminance)
        });
        *REPORTED.lock().unwrap_or_else(|e| e.into_inner()) = r;
        REPORTED_READS.fetch_add(1, Ordering::AcqRel);
    }
}

/// Host display HDR luminance `[min, max, max_full_frame]` in nits when
/// `CLANCY_HDR=1` and the Windows display is in HDR mode.
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !hdr_enabled() {
            return None;
        }
        let Some(d) = output_desc() else {
            tracing::warn!("HDR: could not query DXGI output; falling back to SDR");
            return None;
        };
        tracing::info!(
            device = %output_name(&d),
            asked_by = match HDR_ASKED.load(Ordering::Relaxed) {
                2 => "the settings (the hdr row, or CLANCY_HDR through it)",
                _ if env_hdr([std::env::var("CLANCY_HDR").ok(), std::env::var("DARNER_HDR").ok()].iter().map(Option::as_deref)).is_none() => {
                    "CLANCY_AUTO_HDR (Windows HDR decides)"
                }
                _ => "the variable",
            },
            color_space = d.ColorSpace.0,
            min_nits = d.MinLuminance,
            max_nits = d.MaxLuminance,
            max_full_nits = d.MaxFullFrameLuminance,
            "HDR display output queried via DXGI"
        );
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::warn!(
                color_space = d.ColorSpace.0,
                "HDR: Windows display is not in HDR mode; falling back to SDR"
            );
            return None;
        }
        let env_max = std::env::var("CLANCY_HDR_MAX_NITS").or_else(|_| std::env::var("DARNER_HDR_MAX_NITS")).ok();
        let override_max = nits_wanted(asked_nits(MAX_NITS_ASKED.load(Ordering::Relaxed)), env_max_nits(env_max.as_deref()));
        let min = if d.MinLuminance > 0.0 && d.MinLuminance.is_finite() {
            d.MinLuminance
        } else {
            0.001
        };
        let mut max = if d.MaxLuminance > 100.0 && d.MaxLuminance.is_finite() {
            d.MaxLuminance
        } else {
            1000.0
        };
        let mut max_full = if d.MaxFullFrameLuminance > 100.0 && d.MaxFullFrameLuminance.is_finite() {
            d.MaxFullFrameLuminance
        } else {
            max
        };
        if let Some(m) = override_max {
            max = m;
            max_full = max_full.min(m);
        }
        Some([min, max, max_full])
    })
}

/// Configures the swap chain color space for HDR10 when `CLANCY_HDR=1` is active
/// and the back buffer is 10-bit (`DXGI_FORMAT_R10G10B10A2_UNORM`).
pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    let want_hdr = display_info().is_some() && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let cs = if want_hdr {
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
    } else {
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
    };
    let ok = unsafe { swap_chain.SetColorSpace1(cs) }.is_ok();
    HDR_ACTIVE.store(want_hdr && ok, Ordering::Relaxed);
    if want_hdr {
        if ok {
            tracing::info!("swap chain: HDR10 (DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) active");
        } else {
            tracing::warn!("swap chain: SetColorSpace1(HDR10) failed; presenting SDR");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HDR_ASKED, MAX_NITS_RANGE, PAPER_WHITE_RANGE, ask_hdr, asked_bits, asked_nits, asked_on, auto_hdr_asked, default_hdr,
        env_hdr, env_max_nits, env_paper_white, hdr_wanted, nits_wanted,
    };
    use std::sync::atomic::Ordering;

    #[test]
    fn the_settings_row_has_the_last_word_on_hdr_and_nothing_asked_leaves_the_variable() {
        for auto in [false, true] {
            assert!(!hdr_wanted(0, Some(false), auto));
            assert!(hdr_wanted(0, Some(true), auto));
            assert!(!hdr_wanted(1, Some(true), auto));
            assert!(!hdr_wanted(1, None, auto));
            assert!(hdr_wanted(2, Some(false), auto));
            assert!(hdr_wanted(2, None, auto));
        }
        assert!(!hdr_wanted(0, None, false), "off by default");
    }

    #[test]
    fn the_hdr_row_at_default_is_on_only_with_auto_hdr_and_a_display_in_hdr() {
        // Without the variable: off, on any display.
        for display in [None, Some(false), Some(true)] {
            for active in [false, true] {
                assert!(!default_hdr(false, display, active), "{display:?} {active}");
            }
        }
        // With it: on where Windows has the display in HDR mode, off on one in SDR (the variable
        // asks, the display decides), whatever the swap chain was made as.
        assert!(default_hdr(true, Some(true), false));
        assert!(!default_hdr(true, Some(false), true));
        assert!(!default_hdr(true, Some(false), false));
        // Before the display is read: as the swap chain was made.
        assert!(default_hdr(true, None, true));
        assert!(!default_hdr(true, None, false));
    }

    #[test]
    fn auto_hdr_is_asked_only_where_nothing_else_says_on_or_off() {
        // Nothing asked and no variable: CLANCY_AUTO_HDR decides (Windows HDR then decides on
        // the display, `display_info`).
        assert!(hdr_wanted(0, None, true));
        // An explicit off, by the row or the variable, stays off.
        assert!(!hdr_wanted(1, None, true));
        assert!(!hdr_wanted(0, Some(false), true));
        for on in ["1", "on", " ON ", "true", "True\r\n"] {
            assert!(auto_hdr_asked(Some(on)), "{on:?}");
        }
        for off in [None, Some(""), Some("0"), Some("off"), Some("auto"), Some("2")] {
            assert!(!auto_hdr_asked(off), "{off:?}");
        }
    }

    #[test]
    fn the_hdr_variables_say_nothing_unset_and_on_where_one_asks() {
        assert_eq!(env_hdr([None, None].into_iter()), None);
        assert_eq!(env_hdr([Some("0"), None].into_iter()), Some(false));
        assert_eq!(env_hdr([None, Some("1")].into_iter()), Some(true));
        assert_eq!(env_hdr([Some("0"), Some("1")].into_iter()), Some(true));
        assert_eq!(env_hdr([Some(" "), None].into_iter()), None, "blank is unset");
    }

    #[test]
    fn on_off_paper_white_and_peak_are_decided_the_same_way() {
        // What the settings ask goes first for each (they hand over the
        // variable's value where one is set), the variable read here last.
        assert_eq!(nits_wanted(Some(203.0), Some(150.0)), Some(203.0));
        assert_eq!(nits_wanted(None, Some(150.0)), Some(150.0));
        assert_eq!(nits_wanted(None, None), None);
        for (asked, env) in [(Some(true), false), (Some(false), true), (None, true), (None, false)] {
            let code = match asked {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            };
            let nits = nits_wanted(asked.map(|on| if on { 1.0 } else { 0.0 }), Some(if env { 1.0 } else { 0.0 }));
            assert_eq!(hdr_wanted(code, Some(env), false), nits == Some(1.0), "asked {asked:?}, variable {env}");
        }
    }

    #[test]
    fn the_peak_variable_is_a_number_within_its_range_or_nothing() {
        assert_eq!(env_max_nits(None), None);
        assert_eq!(env_max_nits(Some("bright")), None);
        assert_eq!(env_max_nits(Some("NaN")), None);
        assert_eq!(env_max_nits(Some(" 1450 ")), Some(1450.0));
        assert_eq!(env_max_nits(Some("50")), Some(200.0));
        assert_eq!(env_max_nits(Some("99999")), Some(10_000.0));
    }

    #[test]
    fn the_hdr_row_is_kept_as_asked_for_the_one_read_at_the_titles_question() {
        // `clancy_hle::settings::load` asks before a title thread runs; the
        // title's question (`display_info`) reads this once.
        ask_hdr(Some(true));
        assert_eq!(HDR_ASKED.load(Ordering::Relaxed), 2);
        ask_hdr(Some(false));
        assert_eq!(HDR_ASKED.load(Ordering::Relaxed), 1);
        ask_hdr(None);
        assert_eq!(HDR_ASKED.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_value_asked_for_is_kept_within_its_range_and_none_is_none() {
        assert_eq!(asked_nits(asked_bits(None, PAPER_WHITE_RANGE)), None);
        assert_eq!(asked_nits(asked_bits(Some(f32::NAN), PAPER_WHITE_RANGE)), None);
        assert_eq!(asked_nits(asked_bits(Some(203.0), PAPER_WHITE_RANGE)), Some(203.0));
        assert_eq!(asked_nits(asked_bits(Some(20.0), PAPER_WHITE_RANGE)), Some(80.0));
        assert_eq!(asked_nits(asked_bits(Some(900.0), PAPER_WHITE_RANGE)), Some(500.0));
        assert_eq!(asked_nits(asked_bits(Some(1500.0), MAX_NITS_RANGE)), Some(1500.0));
        assert_eq!(asked_nits(asked_bits(Some(50.0), MAX_NITS_RANGE)), Some(200.0));
        assert_eq!(asked_nits(asked_bits(Some(1e9), MAX_NITS_RANGE)), Some(10_000.0));
    }

    #[test]
    fn the_paper_white_is_150_unless_the_variable_says_a_number() {
        assert_eq!(env_paper_white(None), 150.0);
        assert_eq!(env_paper_white(Some("abc")), 150.0);
        assert_eq!(env_paper_white(Some("NaN")), 150.0);
        assert_eq!(env_paper_white(Some(" 203 ")), 203.0);
        assert_eq!(env_paper_white(Some("50")), 80.0);
        assert_eq!(env_paper_white(Some("2000")), 500.0);
    }

    #[test]
    fn what_windows_reports_is_kept_only_where_it_is_a_number() {
        let r = super::reported_of(true, 0.05, 1015.0, 650.0);
        assert_eq!((r.hdr, r.min, r.max, r.max_full), (true, Some(0.05), Some(1015.0), Some(650.0)));
        // No luminance in the EDID: zeros; a peak under 100 is no HDR peak.
        let r = super::reported_of(false, 0.0, 0.0, f32::NAN);
        assert_eq!((r.hdr, r.min, r.max, r.max_full), (false, None, None, None));
        assert_eq!(super::reported_of(true, -1.0, 80.0, 270.0).max, None);
    }

    /// The display is read on the reader's thread, never by the caller: a read ends after the
    /// ask; a stop alone reads nothing.
    #[test]
    fn the_display_is_read_on_a_thread_of_its_own() {
        assert!(super::reads_on(None) && super::reads_on(Some(true)) && !super::reads_on(Some(false)));
        let before = super::reported_reads();
        super::read_reported();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while super::reported_reads() == before {
            assert!(std::time::Instant::now() < deadline, "no read ended");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        super::watch_reported(false);
    }

    #[test]
    fn hdr_is_asked_for_by_1_with_spaces_around_it() {
        // `set CLANCY_HDR=1 && clancy.exe ...` in cmd leaves `1 `.
        for v in ["1", "1 ", " 1", "\t1\r\n"] {
            assert!(asked_on(v), "{v:?} asks for HDR");
        }
        for v in ["", "0", " 0 ", "10", "on"] {
            assert!(!asked_on(v), "{v:?} does not");
        }
    }
}
