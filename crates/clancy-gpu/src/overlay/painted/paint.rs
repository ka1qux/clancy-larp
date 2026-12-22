//! What a painted panel is drawn from: the figures of the moment ([`Snapshot`]).

/// The figures a painted panel is drawn from, taken every half second.
#[derive(Clone)]
pub(super) struct Snapshot {
    /// The title's frame rate, its frame time and the 1 % low's rate.
    pub(super) fps: f64,
    pub(super) frame_ms: f64,
    pub(super) low1_fps: f64,
    /// The frames a second the screen shows (generated ones included) while frame generation
    /// runs (`perf::shown_rate`); `None` without it.
    pub(super) shown: Option<f64>,
    /// Whether enough frames count for the 1 % low (until then it shows a dash).
    pub(super) counted: bool,
    /// The last counted frames' times (ms), oldest first, at most `small::FRAMES`.
    pub(super) times: Vec<f32>,
    pub(super) height: u32,
    /// The play time (`perf::playtime_line`).
    pub(super) playtime: Option<String>,
}
