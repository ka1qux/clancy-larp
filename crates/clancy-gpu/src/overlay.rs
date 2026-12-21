//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`clancy_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, and the performance
//! warnings ([`warnings`]) under it, each shown and hidden on its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

mod font;
pub mod perf;
mod sensors;
mod painted;
pub mod panels;
pub mod warnings;

/// The settings menu (F10) as a painted card at the right of the output, with the mouse
/// (`painted/menu.rs`); and whether the menu and the pipelines' progress are painted cards.
pub use painted::menu as card;
/// The HDR calibration (F10): its test patterns over the output and its card at the foot.
pub use painted::hdrcal;
pub(crate) use painted::notice;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// The columns kept clear between a row's left text and a value held
/// against its right edge, by [`Panel::fit`].
const FIT_GAP: u16 = 2;

impl Panel {
    /// Widens the panel to what its rows need, at least `least` columns, and
    /// moves every span held against the right edge (its last column the
    /// edge's) out with it. A row needs a span that ends past the edge, and
    /// a value at the edge [`FIT_GAP`] columns clear of the text before it.
    /// The panels lay their values against a width their English labels fit
    /// in; translated labels run longer ("não nomeada por nenhum pool" is 27
    /// columns of a 30-column panel), and a fixed width drew them under their
    /// values. A head row's first span takes two columns a character.
    pub fn fit(mut self, least: u16) -> Self {
        let edge = self.columns;
        let width = |row: &Row, i: usize| {
            let big = if row.band == Band::Head && i == 0 { 2 } else { 1 };
            clancy_core::i18n::display_width(&row.spans[i].text) as u16 * big
        };
        let mut wanted = edge.max(least);
        for row in &self.rows {
            if matches!(row.band, Band::Bars(_) | Band::Meter { .. } | Band::Rule) {
                continue;
            }
            let mut spans: Vec<(u16, u16)> =
                (0..row.spans.len()).map(|i| (row.spans[i].column, row.spans[i].column + width(row, i))).collect();
            spans.sort_unstable();
            let mut reach = 0u16;
            for (start, end) in spans {
                if end == edge && start > 0 && reach > 0 {
                    // Moved out by what it lacks, it ends that far past the edge.
                    wanted = wanted.max(edge + (reach + FIT_GAP).saturating_sub(start));
                } else {
                    wanted = wanted.max(end);
                }
                reach = reach.max(end);
            }
        }
        let moved = wanted - edge;
        if moved > 0 {
            for row in &mut self.rows {
                for i in 0..row.spans.len() {
                    if row.spans[i].column + width(row, i) == edge && row.spans[i].column > 0 {
                        row.spans[i].column += moved;
                    }
                }
            }
        }
        self.columns = wanted;
        self
    }
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]), the middle of its top ([`show_at_top`]) and under
/// that (a performance warning, [`show_ready_warning`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
    Warning = 3,
}

/// In the order they are drawn: the top's before the warning's, which goes under it.
const PLACES: [Place; 4] = [Place::Middle, Place::Corner, Place::Top, Place::Warning];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Content)>>,
}

/// Paints a picture for an output `width` x `height`: its size and its
/// pixels (RGBA in display values, rows top to bottom; the alpha is how
/// solid each pixel is over the frame), or none if it does not fit.
pub type Painter = std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)> + Send + Sync>;

/// What a place shows: a panel of text, a picture painted by its owner at each present that
/// needs it, or a picture made ready by its owner's thread ([`Ready`]); and where a picture goes.
#[derive(Clone)]
enum Content {
    Panel(Panel),
    Painted(Painter, Anchor),
    Ready(std::sync::Arc<Ready>, Anchor),
}

/// A picture painted on its owner's thread and made ready there for an output: squeezed for the
/// window's stretch ([`squeeze_of`]), as straight RGBA, and copied into an upload buffer. The
/// present only copies it once into the card's memory, which the blend pass reads at each
/// present (`copy::record`).
pub(crate) struct Ready {
    /// The output and the squeeze it was made for.
    output: (u32, u32),
    squeeze: (u32, u32),
    /// Its size, and its size as painted (before the squeeze).
    size: (u32, u32),
    painted: (u32, u32),
    /// Its rows, `size.0 * 4` bytes each, in an upload buffer (none without the host: tests).
    upload: Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource>,
    /// Its pixels, for a back buffer the blend pass cannot draw on.
    rgba: Vec<[u8; 4]>,
    /// Called once if the picture is asked for on another output or squeeze: its owner paints
    /// it again.
    stale: Option<Box<dyn Fn() + Send + Sync>>,
    stale_said: AtomicBool,
}

// SAFETY: D3D12 objects are free-threaded; the rest is plain data.
unsafe impl Send for Ready {}
// SAFETY: as above; nothing in it changes but an atomic.
unsafe impl Sync for Ready {}

/// `px` (straight RGBA, `w` by `h`) painted for `output`, made ready on this thread: squeezed as
/// the window's stretch asks, and copied into an upload buffer. `stale` is called once if the
/// output or the stretch changed before it was shown.
pub(crate) fn ready(w: u32, h: u32, px: Vec<[u8; 4]>, output: (u32, u32), stale: Option<Box<dyn Fn() + Send + Sync>>) -> std::sync::Arc<Ready> {
    let squeeze = squeeze_of(output.0, output.1);
    let (nw, nh, rgba) = squeeze_rgba(px, (w, h), (squeeze.0 as f32 / 4096.0, squeeze.1 as f32 / 4096.0));
    let upload = crate::host::host_if_initialized().and_then(|host| {
        let bytes = u64::from(nw) * u64::from(nh) * 4;
        let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, bytes)?;
        // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
        unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4) };
        Some(resource)
    });
    std::sync::Arc::new(Ready { output, squeeze, size: (nw, nh), painted: (w, h), upload, rgba, stale, stale_said: AtomicBool::new(false) })
}

/// A light over the picture in the middle where the pointer is (the menu's card): a rounded
/// rectangle of white at `alpha`, in the picture's pixels as painted. Drawn by the blend pass,
/// so that a move of the pointer paints nothing again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Light {
    pub rect: (f32, f32, f32, f32),
    pub radius: f32,
    pub alpha: f32,
}

static LIGHT: Mutex<Option<Light>> = Mutex::new(None);

/// The light over the picture in the middle from the next present on (none: off).
pub(crate) fn light(light: Option<Light>) {
    *LIGHT.lock().unwrap_or_else(|e| e.into_inner()) = light;
}

/// `light` (in the pixels of a picture `painted` large) as the blend pass takes it for the
/// picture shown `shown` large: its corners, radius and alpha.
fn lit(light: Option<Light>, painted: (u32, u32), shown: (u32, u32)) -> Option<[f32; 6]> {
    let l = light.filter(|l| l.alpha > 0.0 && painted.0 > 0 && painted.1 > 0)?;
    let (kx, ky) = (shown.0 as f32 / painted.0 as f32, shown.1 as f32 / painted.1 as f32);
    let (x, y, w, h) = l.rect;
    Some([x * kx, y * ky, (x + w) * kx, (y + h) * ky, l.radius * kx.min(ky), l.alpha])
}

/// Where a painted picture is put on the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    /// In the middle.
    Centre,
    /// Against the right edge, a margin from it, in the middle of the height (the menu's card).
    Right,
    /// In the middle of the top, a margin below it (the pipelines' progress card).
    Top,
    /// In the corner the panels' menu chose (the performance panels).
    Corner,
    /// In the middle of the top, under the picture at the top while one shows (a performance
    /// warning, under the pipelines' progress).
    BelowTop,
    /// In the middle of the bottom, a margin above it (the HDR calibration's card).
    Bottom,
}

/// The margin a painted card keeps from the output's edges: 14 pixels of a screen 941 high.
fn card_margin(height: u32) -> u32 {
    (14 * height).div_ceil(941)
}

/// Where a picture `(w, h)` goes on an output `(width, height)` as `anchor` says.
fn anchored(anchor: Anchor, (w, h): (u32, u32), (width, height): (u32, u32)) -> (u32, u32) {
    let margin = card_margin(height);
    let (room_x, room_y) = (width.saturating_sub(w), height.saturating_sub(h));
    match anchor {
        Anchor::Centre => (room_x / 2, room_y / 2),
        Anchor::Right => (room_x.saturating_sub(margin), room_y / 2),
        Anchor::Top => (room_x / 2, margin.min(room_y)),
        Anchor::Corner => panels::place((w, h), (width, height), margin),
        Anchor::BelowTop => (room_x / 2, below_top(TOP_BOTTOM.load(Ordering::Relaxed), height).min(room_y)),
        Anchor::Bottom => (room_x / 2, room_y.saturating_sub(margin)),
    }
}

/// How far down the output the picture at the top ends at the present that drew it last, 0 while
/// none shows: the warning goes under it.
static TOP_BOTTOM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Where a picture under the top's goes down an output `height` high, the top's ending at
/// `top_bottom` (0: none shows): a margin below it, or the top's own margin.
fn below_top(top_bottom: u32, height: u32) -> u32 {
    let margin = card_margin(height);
    if top_bottom == 0 { margin } else { top_bottom + margin / 2 }
}

/// The output's size at the last present that drew a panel, as `width << 32 | height` (0: none).
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// The output's size the panels were last drawn on, if any were.
pub fn output() -> Option<(u32, u32)> {
    match OUTPUT.load(Ordering::Relaxed) {
        0 => None,
        v => Some(((v >> 32) as u32, v as u32)),
    }
}

/// Where the picture in the middle was last put: the output's size, its corner and its size there
/// (after the window's squeeze), for the mouse over the menu's card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub output: (u32, u32),
    pub at: (u32, u32),
    pub size: (u32, u32),
}

static PLACED: Mutex<Option<Placed>> = Mutex::new(None);
/// Where the warning was last put ([`Placed`]), for a click on it.
static WARNING_PLACED: Mutex<Option<Placed>> = Mutex::new(None);

/// Where the warning was last put, while one shows.
pub(crate) fn warning_placed() -> Option<Placed> {
    if !SLOTS[Place::Warning as usize].shown.load(Ordering::Acquire) {
        return None;
    }
    *WARNING_PLACED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where the picture in the middle was last put, while one shows.
pub fn placed() -> Option<Placed> {
    if !SLOTS[Place::Middle as usize].shown.load(Ordering::Acquire) {
        return None;
    }
    *PLACED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the settings menu and the pipelines' progress are the painted cards of 2.0
/// (`CLANCY_MENU_CARD`, on unless `0`, `off` or `false`): the menu at the right of the output with
/// the mouse, the progress a card at the top. Off, both are as in 1.x.
pub fn cards() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = cards_from(std::env::var("CLANCY_MENU_CARD").ok().as_deref());
        if !on {
            tracing::info!("overlay: the 1.x settings menu and pipelines' progress (CLANCY_MENU_CARD=0)");
        }
        on
    });
    *ON
}

fn cards_from(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

static SLOTS: [Slot; 4] = [const { Slot { shown: AtomicBool::new(false), panel: Mutex::new(None) } }; 4];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) {
    put_content(place, Content::Panel(panel));
}

fn put_content(place: Place, panel: Content) {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    // (The HDR calibration's card is the one picture at the bottom.)
    let calibration = matches!(panel, Content::Ready(_, Anchor::Bottom));
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
    {
        let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        slot.shown.store(true, Ordering::Release);
        SHOWN.store(true, Ordering::Release);
    }
    if place == Place::Middle && !calibration {
        painted::hdrcal::middle_taken();
    }
}

fn take_away(place: Place) {
    {
        let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        SLOTS[place as usize].shown.store(false, Ordering::Release);
        SHOWN.store(SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)), Ordering::Release);
    }
    if place == Place::Middle {
        painted::hdrcal::middle_taken();
    }
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows in the middle, from the next present on, the picture `painter`
/// paints for the output (called again on each show and output change).
pub fn show_painted(painter: Painter) {
    put_content(Place::Middle, Content::Painted(painter, Anchor::Centre));
}

/// Shows in the middle of the right edge, from the next present on, the picture `ready` (the
/// menu's card).
pub(crate) fn show_ready_right(ready: std::sync::Arc<Ready>) {
    put_content(Place::Middle, Content::Ready(ready, Anchor::Right));
}

/// Shows in the middle of the bottom, from the next present on, the picture `ready` in place of
/// the one in the middle (the HDR calibration's card).
pub(crate) fn show_ready_bottom(ready: std::sync::Arc<Ready>) {
    put_content(Place::Middle, Content::Ready(ready, Anchor::Bottom));
}

/// Shows in the middle of the top, from the next present on, the picture `ready` (the pipelines'
/// progress card).
pub(crate) fn show_ready_at_top(ready: std::sync::Arc<Ready>) {
    put_content(Place::Top, Content::Ready(ready, Anchor::Top));
}

/// Shows under the top, from the next present on, the picture `ready` (a performance warning).
pub(crate) fn show_ready_warning(ready: std::sync::Arc<Ready>) {
    put_content(Place::Warning, Content::Ready(ready, Anchor::BelowTop));
}

/// Shows no warning from the next present on.
pub(crate) fn hide_warning() {
    take_away(Place::Warning);
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows in the corner, from the next present on, the picture `ready` (a performance panel).
pub(crate) fn show_ready_in_corner(ready: std::sync::Arc<Ready>) {
    put_content(Place::Corner, Content::Ready(ready, Anchor::Corner));
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
    TOP_BOTTOM.store(0, Ordering::Relaxed);
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look { scale: scale as f32, margin: MARGIN, row: ROW_H, border: true }
    }

    /// The corner panel's: closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look { scale, margin: 12, row: 22, border: false }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

// The panels and the settings menu in Clancy's red (the launcher's accent, 200 16 46).
const BACKGROUND: [u8; 3] = [22, 16, 18];
const BORDER: [u8; 3] = [112, 30, 44];
const TITLE_BAND: [u8; 3] = [46, 18, 24];
const SELECTED_BAND: [u8; 3] = [104, 22, 40];
const RULE: [u8; 3] = [72, 40, 46];
const MARK: [u8; 3] = [238, 241, 246];

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => [238, 241, 246],
        Tone::Text => [214, 220, 230],
        Tone::Dim => [146, 134, 138],
        Tone::Value => [255, 150, 160],
        Tone::Fixed => [228, 182, 100],
        Tone::Now => [132, 204, 148],
        Tone::Later => [212, 170, 112],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) { 1 } else { look.margin }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look) + look.margin + panel.rows.iter().map(|r| row_height(&r.band, look)).sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
    /// A painted picture's own pixels with their alpha: blended over the
    /// frame where the pass for it can be made (`blend`).
    pub(crate) rgba: Option<Vec<[u8; 4]>>,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![BACKGROUND; (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, BORDER);
        fill(0, height - one, width, height, BORDER);
        fill(0, 0, one, height, BORDER);
        fill(width - one, 0, width, height, BORDER);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, TITLE_BAND),
            Band::Selected => fill(px(look.margin / 2), y0, width - px(look.margin / 2), y1, SELECTED_BAND),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(px(look.margin), line, width - px(look.margin), line + one, RULE);
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, RULE);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, RULE);
                let along = |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((u32::from(span.column), at, big, span.text.as_str(), tone(span.tone)));
        }
        y += rh;
    }

    /// `colour` over `pixel` by `cover`, the share of the pixel the letter covers.
    fn ink(pixel: &mut [u8; 3], colour: [u8; 3], cover: f32) {
        if cover == 1.0 {
            // What the mixing gives at 1.
            *pixel = colour;
        } else if cover > 0.0 {
            *pixel = std::array::from_fn(|n| {
                let under = f32::from(pixel[n]);
                (under + (f32::from(colour[n]) - under) * cover).round() as u8
            });
        }
    }

    let is_zh_tw = clancy_core::i18n::language() == "zh-TW";
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for c in text.chars() {
            let cw = clancy_core::i18n::char_width(c) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                continue;
            }
            if c.is_ascii() {
                let glyph = font::glyph(c);
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + glyph[0].len() as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                // A picture column covers the same glyph columns on every row: their
                // bounds are worked out once a glyph, a strip of columns at a time so a
                // large heading needs no heap.
                const STRIP: usize = 16;
                let glyph_w = glyph[0].len();
                for strip in (x0..x1).step_by(STRIP) {
                    let mut bounds = [(0.0f32, 0.0f32, 0usize, 0usize); STRIP];
                    for (x, b) in (strip..x1).zip(&mut bounds) {
                        let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                        *b = (u0, u1, u0 as usize, glyph_w.min(u1.ceil() as usize));
                    }
                    for y in y0..y1 {
                        let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                        let row = &mut pixels[(y * width + strip) as usize..(y * width + x1) as usize];
                        for (pixel, &(u0, u1, from, to)) in row.iter_mut().zip(&bounds) {
                            let mut cover = 0.0f32;
                            for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                                let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                                for gx in from..to {
                                    if glyph[gy][gx] {
                                        cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                                    }
                                }
                            }
                            ink(pixel, colour, (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0));
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                ink(&mut pixels[(y * width + x) as usize], colour, f32::from(alpha) / 255.0);
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        pixels,
        rgba: None,
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// A display value (sRGB) as a linear one.
fn linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    // A channel is a byte: its 256 values are made linear halves once, not a power per channel
    // of every pixel of every panel.
    static LINEAR: std::sync::LazyLock<[u16; 256]> = std::sync::LazyLock::new(|| std::array::from_fn(|v| half(linear(v as u8))));
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let linear = &*LINEAR;
                        let v = [linear[usize::from(r)], linear[usize::from(g)], linear[usize::from(b)], half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    output: (u32, u32),
    squeeze_by: (f32, f32),
    draw: impl FnOnce(&Panel) -> Option<(Picture, u32)>,
) -> Option<(u64, Got)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    match panel {
        Content::Panel(panel) => {
            let (picture, inset) = draw(&panel)?;
            Some((number, Got::Picture(picture, inset, None)))
        }
        Content::Ready(ready, anchor) => {
            let squeeze = ((squeeze_by.0 * 4096.0).round() as u32, (squeeze_by.1 * 4096.0).round() as u32);
            if ready.output != output || ready.squeeze != squeeze || ready.size.0 == 0 || ready.size.1 == 0 {
                if !ready.stale_said.swap(true, Ordering::Relaxed)
                    && let Some(stale) = &ready.stale
                {
                    stale();
                }
                return None;
            }
            Some((number, Got::Ready(ready, anchor)))
        }
        Content::Painted(paint, anchor) => {
            let (width, height, pixels) = paint(output.0, output.1)?;
            if width == 0 || height == 0 || pixels.len() != (width * height) as usize {
                return None;
            }
            let rgb = pixels.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
            let picture = Picture { width, height, pixels: rgb, rgba: Some(pixels) };
            Some((number, Got::Picture(squeeze(picture, squeeze_by.0, squeeze_by.1), 0, Some(anchor))))
        }
    }
}

/// What [`picture`] gives: a picture drawn now (its inset from the edges, and where it goes if it
/// was painted), or one made ready by its owner.
enum Got {
    Picture(Picture, u32, Option<Anchor>),
    Ready(std::sync::Arc<Ready>, Anchor),
}

/// `px` (`w` by `h`, straight RGBA) made `fx` as wide and `fy` as high, as [`squeeze`] does.
fn squeeze_rgba(px: Vec<[u8; 4]>, (w, h): (u32, u32), (fx, fy): (f32, f32)) -> (u32, u32, Vec<[u8; 4]>) {
    let picture = squeeze(Picture { width: w, height: h, pixels: Vec::new(), rgba: Some(px) }, fx, fy);
    (picture.width, picture.height, picture.rgba.unwrap_or_default())
}

/// `picture` made `fx` as wide and `fy` as high, each pixel the mean of what it covers:
/// the window stretches the swap chain's buffer to another shape (a monitor wider than
/// 16:9), and the title's picture is drawn narrower to make up for it
/// (`planes::aspect_viewport`); so is a panel, or the window would stretch it.
fn squeeze(picture: Picture, fx: f32, fy: f32) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let nw = ((w as f32 * fx).round() as usize).clamp(1, w.max(1));
    let nh = ((h as f32 * fy).round() as usize).clamp(1, h.max(1));
    if nw == w && nh == h {
        return picture;
    }
    // Each of `to` taking the mean of the `from` it covers, along one axis.
    fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
        let step = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
                (a.floor() as usize..(b.ceil() as usize).min(from))
                    .map(|j| (j, ((j + 1) as f32).min(b) - (j as f32).max(a)))
                    .filter(|&(_, wt)| wt > 0.0)
                    .map(|(j, wt)| (j, wt / step))
                    .collect()
            })
            .collect()
    }
    // The pixels of `N` channels, `w` x `h`, made `nw` x `nh`.
    fn resample<const N: usize>(from: &[[u8; N]], (w, h): (usize, usize), (nw, nh): (usize, usize)) -> Vec<[u8; N]> {
        let (wx, wy) = (weights(w, nw), weights(h, nh));
        let mut across = vec![[0f32; N]; nw * h];
        for y in 0..h {
            for (x, taps) in wx.iter().enumerate() {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = from[y * w + j];
                    for n in 0..N {
                        sum[n] += f32::from(p[n]) * wt;
                    }
                }
                across[y * nw + x] = sum;
            }
        }
        let mut pixels = vec![[0u8; N]; nw * nh];
        for (y, taps) in wy.iter().enumerate() {
            for x in 0..nw {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = across[j * nw + x];
                    for n in 0..N {
                        sum[n] += p[n] * wt;
                    }
                }
                pixels[y * nw + x] = sum.map(|v| v.round().clamp(0.0, 255.0) as u8);
            }
        }
        pixels
    }
    let rgba = picture.rgba.as_deref().map(|p| resample(p, (w, h), (nw, nh)));
    // (A painted picture's colours are its RGBA's: none kept twice.)
    let pixels = match (&rgba, picture.pixels.is_empty()) {
        (Some(_), true) => Vec::new(),
        (Some(rgba), false) => rgba.iter().map(|&[r, g, b, _]| [r, g, b]).collect(),
        (None, _) => resample(&picture.pixels, (w, h), (nw, nh)),
    };
    Picture { width: nw as u32, height: nh as u32, pixels, rgba }
}

/// How much narrower (or lower) a panel is drawn on an output `width` x `height`, so that
/// the window's stretch gives it back its shape, in 4096ths: `(4096, 4096)` when the
/// window has the buffer's shape.
fn squeeze_of(width: u32, height: u32) -> (u32, u32) {
    match crate::planes::aspect_viewport([width, height]) {
        Some(vp) if width > 0 && height > 0 => (
            ((vp.Width / width as f32) * 4096.0).round().clamp(256.0, 4096.0) as u32,
            ((vp.Height / height as f32) * 4096.0).round().clamp(256.0, 4096.0) as u32,
        ),
        _ => (4096, 4096),
    }
}

pub(crate) use copy::record;

/// A painted picture blended over the back buffer by each pixel's alpha:
/// one triangle whose pixel shader reads the picture from an upload
/// buffer.
mod blend {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::s;

    use crate::host::{Host, transition};

    const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=14, b0), SRV(t0)"
cbuffer Set : register(b0) {
    uint left; uint top; uint pitch; uint linear_light; uint wide; uint high; uint pq; float paper_white;
    // A light over the picture: a rounded rectangle (its corners, in the picture's pixels, its
    // corners' radius) of white at `light_alpha` (0: none).
    float4 light; float light_radius; float light_alpha;
};
ByteAddressBuffer picture : register(t0);
static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};
[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
[RootSignature(RS)]
float4 shade(float4 at : SV_Position) : SV_Target {
    // Kept inside the picture: helper lanes past its edge must not read
    // outside the buffer (a root view has no bounds check).
    uint2 p = uint2(clamp(int2(at.xy) - int2(left, top), int2(0, 0), int2(wide, high) - 1));
    uint word = picture.Load(p.y * pitch + p.x * 4);
    float4 c = float4(word & 255, (word >> 8) & 255, (word >> 16) & 255, word >> 24) / 255.0;
    if (light_alpha > 0) {
        float2 q = float2(p) + 0.5;
        float2 half_size = (light.zw - light.xy) * 0.5;
        float2 d = abs(q - (light.xy + half_size)) - (half_size - light_radius);
        float dist = length(max(d, 0)) + min(max(d.x, d.y), 0) - light_radius;
        float h = saturate(0.5 - dist) * light_alpha;
        float a = h + c.a * (1 - h);
        c.rgb = a > 0 ? (h + c.rgb * c.a * (1 - h)) / a : c.rgb;
        c.a = a;
    }
    if (linear_light != 0) {
        float3 lo = c.rgb / 12.92;
        float3 hi = pow((c.rgb + 0.055) / 1.055, 2.4);
        c.rgb = lerp(hi, lo, step(c.rgb, 0.04045));
    }
    if (pq != 0) {
        c.rgb = mul(BT709_TO_BT2020, pow(c.rgb, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(c.rgb), PQ_M1);
        c.rgb = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    return c;
}
"#;

    struct Pass {
        root: ID3D12RootSignature,
        vs: Vec<u8>,
        ps: Vec<u8>,
        made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    }
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Pass {}
    // SAFETY: as above.
    unsafe impl Sync for Pass {}

    fn pass(host: &Host) -> Option<&'static Pass> {
        static PASS: OnceLock<Option<Pass>> = OnceLock::new();
        PASS.get_or_init(|| {
            let made = || -> windows::core::Result<Pass> {
                let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
                let ps = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1"))?;
                // SAFETY: the root signature is inside the pixel shader.
                let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, &ps[..])? };
                Ok(Pass { root, vs, ps, made: Mutex::default() })
            };
            made().inspect_err(|e| tracing::warn!(error = %e, "overlay: no blend pass, the menu is drawn solid")).ok()
        })
        .as_ref()
    }

    fn pipeline(host: &Host, pass: &Pass, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = pass.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == format.0) {
            return p.clone();
        }
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        let p = unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&pass.root),
                VS: code(&pass.vs[..]),
                PS: code(&pass.ps[..]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            host.device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        }
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "overlay: no blend pipeline for this format"))
        .ok();
        made.push((format.0, p.clone()));
        p
    }

    fn takes(format: DXGI_FORMAT) -> bool {
        [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT]
            .contains(&format)
    }

    /// Whether a picture can be blended over a back buffer of `format`.
    pub(super) fn ready(host: &Host, format: DXGI_FORMAT) -> bool {
        takes(format) && pass(host).is_some_and(|p| pipeline(host, p, format).is_some())
    }

    /// Records `picture` (RGBA rows `pitch` bytes apart, `size` pixels)
    /// blended over `back` (a copy destination, left so) at `at`, its colours at `paper_white` nits
    /// in HDR10.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        picture: &ID3D12Resource,
        pitch: u32,
        at: (u32, u32),
        size: (u32, u32),
        light: Option<[f32; 6]>,
        paper_white: f32,
    ) -> bool {
        if !takes(format) || at.0 >= width || at.1 >= height {
            return false;
        }
        let Some(pass) = pass(host) else { return false };
        let Some(pipeline) = pipeline(host, pass, format) else { return false };
        let rtv = host.rtv(0, Some(back), None);
        let linear = u32::from(format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        let pq = u32::from(format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active());
        let l = light.unwrap_or([0.0; 6]);
        let words = [
            at.0,
            at.1,
            pitch,
            linear,
            size.0.max(1),
            size.1.max(1),
            pq,
            paper_white.to_bits(),
            l[0].to_bits(),
            l[1].to_bits(),
            l[2].to_bits(),
            l[3].to_bits(),
            l[4].to_bits(),
            l[5].to_bits(),
        ];
        let rect = RECT {
            left: at.0 as i32,
            top: at.1 as i32,
            right: (at.0 + size.0).min(width) as i32,
            bottom: (at.1 + size.1).min(height) as i32,
        };
        // SAFETY: an open list; live resources; the pass lives as long as the process.
        unsafe {
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            list.SetGraphicsRootSignature(&pass.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetGraphicsRootShaderResourceView(1, picture.GetGPUVirtualAddress());
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[rect]);
            list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        true
    }
}

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{Anchor, Got, Look, PLACES, Panel, Picture, Place, SLOTS, Texel, anchored, encode, picture, raster, scale, size, squeeze, squeeze_of};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32, (u32, u32)),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// The buffer holds RGBA blended over the frame, not a texture copied.
        blend: bool,
        /// Where a painted picture goes (none: a panel of text, at its place's own).
        anchor: Option<Anchor>,
        /// A painted picture's size as painted (the light over it is in its pixels).
        painted: (u32, u32),
        /// The upload buffer a picture was just copied from into the card's memory, and the
        /// thread whose list holds that copy: until that thread records again (its list with the
        /// copy then submitted), a list recorded on another thread (frame generation's pacer)
        /// reads the upload buffer, which the copy might not have reached yet on the queue.
        staging: Option<(ID3D12Resource, std::thread::ThreadId)>,
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// The scale the corner's panel is drawn at: the monitor's scale for
    /// text (its DPI over 96) times how much the picture is stretched into
    /// the window, so that the panel is as large on the screen as the
    /// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
    /// are 18 pixels, a little above the system's own text. In eighths, so
    /// that the panel's edges fall the same from one drawing to the next.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 { back_height as f32 / client_height as f32 } else { 1.0 };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 4] = [const { Mutex::new(None) }; 4];

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        let texel = texel(format)?;
        super::OUTPUT.store((u64::from(width) << 32) | u64::from(height), std::sync::atomic::Ordering::Relaxed);
        let mut buffers = Vec::new();
        // The HDR calibration's patterns over all of the frame, under its card (in the middle);
        // the other panels are left out meanwhile, so nothing lights the patterns.
        let calibrating = super::painted::hdrcal::pattern_on();
        if calibrating {
            super::painted::hdrcal::record(host, list, back, format, (width, height));
        }
        for &place in &PLACES {
            if calibrating && place != Place::Middle {
                continue;
            }
            if SLOTS[place as usize].shown.load(std::sync::atomic::Ordering::Acquire) {
                record_one(host, list, back, format, texel, width, height, place, &mut buffers);
            } else if place == Place::Top {
                super::TOP_BOTTOM.store(0, std::sync::atomic::Ordering::Relaxed);
            }
        }
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
        kept: &mut Vec<ID3D12Resource>,
    ) {
        if let Some(buffer) = record_one_kept(host, list, back, format, texel, width, height, place, kept) {
            kept.push(buffer);
        }
    }

    /// [`record_one`]: the buffer the list reads, and into `kept` any other it uses.
    #[allow(clippy::too_many_arguments)]
    fn record_one_kept(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
        kept: &mut Vec<ID3D12Resource>,
    ) -> Option<ID3D12Resource> {
        let mut drawn = DRAWN[place as usize].lock().unwrap_or_else(|e| e.into_inner());
        let sq = squeeze_of(width, height);
        let output = (width, height, format.0, sq);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn { output, buffer: None, number: 0, inset: 0, blend: false, anchor: None, painted: (0, 0), staging: None });
        // The thread that copied records again: its list with the copy was submitted before.
        if d.staging.as_ref().is_some_and(|(_, on)| *on == std::thread::current().id()) {
            d.staging = None;
        }
        let (fx, fy) = (sq.0 as f32 / 4096.0, sq.1 as f32 / 4096.0);
        let draw = |panel: &Panel| {
            let (picture, inset) = match place {
                Place::Middle => {
                    let s = scale(panel, width, height);
                    (s > 0).then_some(())?;
                    (raster(panel, Look::menu(s)), 0)
                }
                Place::Corner | Place::Top | Place::Warning => {
                    let look = Look::corner(corner_scale(height));
                    let (w, h) = size(panel, &look);
                    (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height).then_some(())?;
                    (raster(panel, look), look.px(CORNER_INSET))
                }
            };
            Some((squeeze(picture, fx, fy), inset))
        };
        let got = picture(place, d.number, (width, height), (fx, fy), draw);
        // A picture made ready by its owner: copied once into the card's memory, which the blend
        // pass reads at each present (the upload buffer is read over the bus once, not at each).
        let got = match got {
            Some((number, Got::Ready(ready, anchor))) if super::blend::ready(host, format) => {
                let (w, h) = ready.size;
                let bytes = u64::from(w) * u64::from(h) * 4;
                let upload = match &ready.upload {
                    Some(upload) => upload.clone(),
                    None => {
                        let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, bytes)?;
                        // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
                        unsafe { std::ptr::copy_nonoverlapping(ready.rgba.as_ptr().cast::<u8>(), data, ready.rgba.len() * 4) };
                        resource
                    }
                };
                let card = crate::heaps::buffer(
                    &host.device,
                    crate::heaps::Kind::Card,
                    crate::hostmem::Pool::Diagnostics,
                    bytes,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_FLAG_NONE,
                );
                let read = match card {
                    Some(card) => {
                        // SAFETY: an open list; both buffers live and `bytes` long; the caller
                        // keeps the upload buffer until the list has run.
                        unsafe {
                            list.CopyBufferRegion(&card, 0, &upload, 0, bytes);
                            list.ResourceBarrier(&[crate::host::transition(
                                &card,
                                D3D12_RESOURCE_STATE_COPY_DEST,
                                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                            )]);
                        }
                        // (Both kept until the list has run, whether or not the blend draws.)
                        kept.push(card.clone());
                        kept.push(upload.clone());
                        d.staging = Some((upload, std::thread::current().id()));
                        card
                    }
                    // (No room in the card's memory: read from the upload buffer, as before.)
                    None => {
                        d.staging = None;
                        upload
                    }
                };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: w,
                        Height: h,
                        Depth: 1,
                        RowPitch: w * 4,
                    },
                };
                d.buffer = Some((read, footprint));
                d.number = number;
                d.inset = 0;
                d.blend = true;
                d.anchor = Some(anchor);
                d.painted = ready.painted;
                return blended(host, list, back, format, width, height, d, place);
            }
            // A back buffer the blend pass cannot draw on: the picture copied, as a panel is.
            Some((number, Got::Ready(ready, anchor))) => {
                let rgb = ready.rgba.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
                let picture = Picture { width: ready.size.0, height: ready.size.1, pixels: rgb, rgba: None };
                Some((number, picture, 0, Some(anchor)))
            }
            Some((number, Got::Picture(picture, inset, anchor))) => Some((number, picture, inset, anchor)),
            None => None,
        };
        if let Some((number, picture, inset, anchor)) = got {
            d.anchor = anchor;
            d.painted = (picture.width, picture.height);
            if let Some(rgba) = picture.rgba.as_ref().filter(|_| super::blend::ready(host, format)) {
                let pitch = u64::from(picture.width) * 4;
                let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
                // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
                unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4) };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                d.buffer = Some((resource, footprint));
                d.number = number;
                d.inset = 0;
                d.blend = true;
                return blended(host, list, back, format, width, height, d, place);
            }
            d.blend = false;
            let pitch = (picture.width as u64 * texel.bytes() as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
            // picture's rows, and nothing reads it yet.
            unsafe { encode(&picture, texel, data, pitch as usize) };
            d.buffer = Some((resource, footprint));
            d.number = number;
            d.inset = inset;
        }
        if d.blend {
            return blended(host, list, back, format, width, height, d, place);
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let inset = d.inset;
        if f.Width + inset > width || f.Height + inset > height {
            return None;
        }
        let (x, y) = match (place, d.anchor) {
            (_, Some(anchor)) => anchored(anchor, (f.Width, f.Height), (width, height)),
            (Place::Middle, None) => ((width - f.Width) / 2, (height - f.Height) / 2),
            (Place::Corner, None) => super::panels::place((f.Width, f.Height), (width, height), inset),
            (Place::Top, None) => ((width - f.Width) / 2, inset),
            (Place::Warning, None) => ((width - f.Width) / 2, super::below_top(0, height)),
        };
        placed(place, (width, height), (x, y), (f.Width, f.Height));
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
        Some(buffer.clone())
    }

    /// The painted picture in `d`, blended over the middle of the output.
    #[allow(clippy::too_many_arguments, reason = "upstream's signature, kept for its merges")]
    fn blended(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
        d: &Drawn,
        place: Place,
    ) -> Option<ID3D12Resource> {
        let (buffer, footprint) = d.buffer.as_ref()?;
        // On another thread than the one whose list copies it, while that list may not be
        // submitted yet: the upload buffer, which holds the same picture.
        let buffer = match &d.staging {
            Some((upload, on)) if *on != std::thread::current().id() => upload,
            _ => buffer,
        };
        let f = footprint.Footprint;
        if f.Width > width || f.Height > height {
            return None;
        }
        let anchor = d.anchor.unwrap_or(if place == Place::Corner { Anchor::Corner } else { Anchor::Centre });
        let at = anchored(anchor, (f.Width, f.Height), (width, height));
        let mut light = None;
        placed(place, (width, height), at, (f.Width, f.Height));
        if place == Place::Middle {
            light = super::lit(*super::LIGHT.lock().unwrap_or_else(|e| e.into_inner()), d.painted, (f.Width, f.Height));
        }
        // The HDR calibration's card: no dimmer than its floor in the peak and black steps.
        let white = match anchor {
            Anchor::Bottom => super::painted::hdrcal::card_white(crate::hdr::paper_white()),
            _ => crate::hdr::paper_white(),
        };
        super::blend::draw(host, list, back, format, (width, height), buffer, f.RowPitch, at, (f.Width, f.Height), light, white)
            .then(|| buffer.clone())
    }

    /// The picture at `place` was put at `at` of an output `output` large, `size` large there:
    /// kept for the mouse over the menu and the warning, and the top's bottom for the warning.
    fn placed(place: Place, output: (u32, u32), at: (u32, u32), size: (u32, u32)) {
        let p = Some(super::Placed { output, at, size });
        match place {
            Place::Middle => *super::PLACED.lock().unwrap_or_else(|e| e.into_inner()) = p,
            Place::Warning => *super::WARNING_PLACED.lock().unwrap_or_else(|e| e.into_inner()) = p,
            Place::Top => super::TOP_BOTTOM.store(at.1 + size.1, std::sync::atomic::Ordering::Relaxed),
            Place::Corner => {}
        }
    }

}

#[cfg(test)]
mod tests {
    use super::{Band, Panel, Row, Span, Tone};

    fn row(spans: &[(u16, &str)]) -> Row {
        Row {
            band: Band::Plain,
            spans: spans.iter().map(|&(column, text)| Span { column, text: text.into(), tone: Tone::Text }).collect(),
        }
    }

    fn columns(row: &Row) -> Vec<u16> {
        row.spans.iter().map(|s| s.column).collect()
    }

    /// The float texel's table gives what each channel converted on its own gave, and the
    /// rows' padding is left alone.
    #[test]
    fn float_overlay_keeps_every_channel_value_and_the_row_padding() {
        let direct = |v: u8| super::half(super::linear(v));
        let picture = super::Picture {
            width: 128,
            height: 2,
            pixels: (0..=255u8).map(|v| [v, !v, v.rotate_left(3)]).collect(),
            rgba: None,
        };
        let pitch = 128 * 8 + 7;
        let mut actual = vec![0xa5; 1 + pitch * 2];
        let mut expected = actual.clone();
        for (i, &[r, g, b]) in picture.pixels.iter().enumerate() {
            let at = 1 + (i / 128) * pitch + (i % 128) * 8;
            for (k, word) in [direct(r), direct(g), direct(b), 0x3c00].into_iter().enumerate() {
                expected[at + k * 2..at + k * 2 + 2].copy_from_slice(&word.to_le_bytes());
            }
        }
        // SAFETY: two whole pitches past the unaligned start are writable.
        unsafe { super::encode(&picture, super::Texel::Rgba16f, actual.as_mut_ptr().add(1), pitch) };
        assert_eq!(actual, expected);
    }

    /// Bitmap letters at a whole scale are the 1x letters' pixels enlarged, a glyph wider than
    /// a strip of columns included.
    #[test]
    fn enlarged_bitmap_text_keeps_every_column_of_each_glyph() {
        let panel = Panel { columns: 5, rows: vec![row(&[(0, "W8Q@M")])] };
        let draw = |scale| super::raster(&panel, super::Look::corner(scale));
        let small = draw(1.0);
        assert!(small.pixels.iter().any(|&p| p != super::BACKGROUND));
        let large = draw(3.0);
        assert_eq!((large.width, large.height), (3 * small.width, 3 * small.height));
        for (y, line) in large.pixels.chunks_exact(large.width as usize).enumerate() {
            for (x, pixel) in line.iter().enumerate() {
                assert_eq!(*pixel, small.pixels[y / 3 * small.width as usize + x / 3], "at {x}, {y}");
            }
        }
    }

    /// The light over the menu's card follows the picture's squeeze; none without alpha.
    #[test]
    fn the_light_follows_the_squeeze() {
        let l = super::Light { rect: (100.0, 50.0, 40.0, 20.0), radius: 6.0, alpha: 0.1 };
        assert_eq!(super::lit(Some(l), (400, 1000), (400, 1000)), Some([100.0, 50.0, 140.0, 70.0, 6.0, 0.1]));
        assert_eq!(super::lit(Some(l), (400, 1000), (300, 1000)), Some([75.0, 50.0, 105.0, 70.0, 4.5, 0.1]));
        assert_eq!(super::lit(Some(super::Light { alpha: 0.0, ..l }), (400, 1000), (400, 1000)), None);
        assert_eq!(super::lit(None, (400, 1000), (400, 1000)), None);
    }

    #[test]
    fn a_panel_whose_labels_fit_keeps_its_width() {
        let panel = Panel { columns: 30, rows: vec![row(&[(0, "named by no pool"), (24, "504 MB")])] }.fit(0);
        assert_eq!(panel.columns, 30);
        assert_eq!(columns(&panel.rows[0]), [0, 24]);
    }

    #[test]
    fn a_long_label_widens_the_panel_and_moves_its_value_out() {
        let panel = Panel {
            columns: 30,
            rows: vec![row(&[(0, "não nomeada por nenhum pool"), (24, "504 MB")]), row(&[(0, "RAM"), (24, "6.3 GB")])],
        }
        .fit(0);
        // 27 columns of label, two clear, six of value.
        assert_eq!(panel.columns, 35);
        assert_eq!(columns(&panel.rows[0]), [0, 29]);
        assert_eq!(columns(&panel.rows[1]), [0, 29]);
    }

    #[test]
    fn a_title_past_the_edge_widens_the_panel() {
        let panel = Panel { columns: 40, rows: vec![row(&[(0, "Carregando cache de pipelines"), (27, "46016 / 84251")])] }
            .fit(0);
        assert_eq!(panel.columns, 44);
        assert_eq!(columns(&panel.rows[0]), [0, 31]);
    }

    #[test]
    fn the_width_does_not_fall_under_the_least_asked() {
        let panel = Panel { columns: 30, rows: vec![row(&[(0, "RAM"), (24, "6.3 GB")])] }.fit(33);
        assert_eq!(panel.columns, 33);
        assert_eq!(columns(&panel.rows[0]), [0, 27]);
    }

    #[test]
    fn a_head_rows_large_figure_counts_twice() {
        let head = Row {
            band: Band::Head,
            spans: vec![
                Span { column: 0, text: "144".into(), tone: Tone::Heading },
                Span { column: 7, text: "(288)".into(), tone: Tone::Text },
                Span { column: 13, text: "fps".into(), tone: Tone::Dim },
                Span { column: 23, text: "6.9 ms".into(), tone: Tone::Value },
            ],
        };
        let panel = Panel { columns: 29, rows: vec![head] }.fit(0);
        assert_eq!(panel.columns, 29);
    }
}
