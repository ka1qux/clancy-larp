//! The benchmark's figures from the run's files: the frames of the metrics CSV
//! (`CLANCY_METRICS`, a line a present) and the card's time by render phase
//! (`CLANCY_CARD_PHASES_CSV`, a block of lines every report, some 5 s).

/// One line of the metrics CSV, the columns the benchmark reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    /// Since the CSV's first line.
    pub time_ms: f64,
    /// Since the present before.
    pub frame_ms: f64,
    pub draws: u64,
    pub ram_commit_mb: u64,
    pub vram_used_mb: u64,
    pub vram_budget_mb: u64,
}

/// Where [`Frame`]'s columns are, by the CSV's header (columns were added
/// over releases; their names stay).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Columns {
    time: usize,
    frame: usize,
    draws: usize,
    commit: usize,
    vram_used: usize,
    vram_budget: usize,
}

/// The draws a frame of the world has at least: the menus and the loading
/// screens draw far fewer (the measuring runs' mark of the world on screen).
pub(crate) const WORLD_DRAWS: u64 = 500;

/// A frame this long or longer is a hitch.
pub(crate) const HITCH_MS: f64 = 50.0;

impl Columns {
    pub(crate) fn from_header(header: &str) -> Option<Columns> {
        let names: Vec<&str> = header.trim().split(',').map(str::trim).collect();
        let at = |name: &str| names.iter().position(|n| *n == name);
        Some(Columns {
            time: at("time_ms")?,
            frame: at("frame_ms")?,
            draws: at("draws")?,
            commit: at("ram_commit_mb")?,
            vram_used: at("vram_used_mb")?,
            vram_budget: at("vram_budget_mb")?,
        })
    }

    /// A line of figures; none for a torn or foreign one.
    pub(crate) fn frame(&self, line: &str) -> Option<Frame> {
        let fields: Vec<&str> = line.trim().split(',').collect();
        let f = |i: usize| fields.get(i).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
        let n = |i: usize| fields.get(i).and_then(|v| v.trim().parse::<u64>().ok());
        Some(Frame {
            time_ms: f(self.time)?,
            frame_ms: f(self.frame)?,
            draws: n(self.draws)?,
            ram_commit_mb: n(self.commit)?,
            vram_used_mb: n(self.vram_used)?,
            vram_budget_mb: n(self.vram_budget)?,
        })
    }
}

/// The time of the first frame of the world ([`WORLD_DRAWS`]).
pub(crate) fn world_at(frames: &[Frame]) -> Option<f64> {
    frames.iter().find(|f| f.draws >= WORLD_DRAWS).map(|f| f.time_ms)
}

/// The figures of the frames of a stretch.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stats {
    pub frames: usize,
    /// The frames' time summed, s.
    pub seconds: f64,
    /// Frames a second over the stretch: frames over their summed time.
    pub fps_avg: f64,
    /// The 1% low: frames a second of the slowest 1% of the frames (their
    /// average time; one frame at least).
    pub fps_p1_low: f64,
    pub ms_avg: f64,
    pub ms_p50: f64,
    /// The 99th percentile of the frame time (nearest rank).
    pub ms_p99: f64,
    /// Frames of [`HITCH_MS`] or longer.
    pub hitches: usize,
    /// The median draws a frame: the scene's mark (two runs of one place
    /// draw within ~10% of each other).
    pub draws_p50: u64,
    pub vram_used_max_mb: u64,
    pub vram_budget_mb: u64,
    pub ram_commit_max_mb: u64,
}

/// The value at percentile `p` (0 to 1) of sorted `values`, by nearest rank.
pub(crate) fn percentile<T: Copy>(sorted: &[T], p: f64) -> Option<T> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p * sorted.len() as f64).ceil() as usize;
    Some(sorted[rank.clamp(1, sorted.len()) - 1])
}

/// The figures of the frames presented from `from_ms` to `to_ms` (their
/// times); none without a frame there.
pub(crate) fn stats(frames: &[Frame], from_ms: f64, to_ms: f64) -> Option<Stats> {
    let window: Vec<&Frame> = frames.iter().filter(|f| f.time_ms > from_ms && f.time_ms <= to_ms && f.frame_ms > 0.0).collect();
    if window.is_empty() {
        return None;
    }
    let n = window.len();
    let total: f64 = window.iter().map(|f| f.frame_ms).sum();
    let mut ms: Vec<f64> = window.iter().map(|f| f.frame_ms).collect();
    ms.sort_by(f64::total_cmp);
    let slowest = n.div_ceil(100);
    let slow_avg = ms[n - slowest..].iter().sum::<f64>() / slowest as f64;
    let mut draws: Vec<u64> = window.iter().map(|f| f.draws).collect();
    draws.sort_unstable();
    // The card's memory is read every 15th present: its zero lines before the first reading are not
    // figures. The budget falls while the game runs (other programs, the system): its lowest counts.
    let vram_budget = window.iter().map(|f| f.vram_budget_mb).filter(|&b| b > 0).min().unwrap_or(0);
    Some(Stats {
        frames: n,
        seconds: total / 1000.0,
        fps_avg: n as f64 * 1000.0 / total,
        fps_p1_low: 1000.0 / slow_avg,
        ms_avg: total / n as f64,
        ms_p50: percentile(&ms, 0.5)?,
        ms_p99: percentile(&ms, 0.99)?,
        hitches: ms.iter().filter(|&&m| m >= HITCH_MS).count(),
        draws_p50: percentile(&draws, 0.5)?,
        vram_used_max_mb: window.iter().map(|f| f.vram_used_mb).max().unwrap_or(0),
        vram_budget_mb: vram_budget,
        ram_commit_max_mb: window.iter().map(|f| f.ram_commit_mb).max().unwrap_or(0),
    })
}

/// What a line of the card phases' CSV is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    /// A queue's sum (`graphics`, `compute`).
    Queue,
    /// A render phase.
    Phase,
}

/// A line of `CLANCY_CARD_PHASES_CSV`: `report,frames,kind,ms_per_frame,stretches_per_frame,longest_ms,name`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhaseRow {
    pub report: u64,
    pub frames: f64,
    pub kind: RowKind,
    pub ms: f64,
    pub name: String,
}

/// A line of the card phases' CSV; none for the header, a torn line or a
/// foreign one. The name is the last field, in double quotes (it may hold
/// commas).
pub(crate) fn phase_row(line: &str) -> Option<PhaseRow> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut fields = line.splitn(7, ',');
    let report = fields.next()?.parse().ok()?;
    let frames = fields.next()?.parse::<f64>().ok().filter(|f| *f > 0.0)?;
    let kind = match fields.next()? {
        "queue" => RowKind::Queue,
        "phase" => RowKind::Phase,
        _ => return None,
    };
    let ms = fields.next()?.parse::<f64>().ok().filter(|m| m.is_finite() && *m >= 0.0)?;
    let (_stretches, _longest) = (fields.next()?, fields.next()?);
    let name = fields.next()?.strip_prefix('"')?.strip_suffix('"')?.to_owned();
    Some(PhaseRow { report, frames, kind, ms, name })
}

/// The card's time of a stretch, ms a frame, from the reports in it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Card {
    /// The graphics queue's sum: the card's time a frame.
    pub graphics_ms: f64,
    pub compute_ms: f64,
    /// Every phase, heaviest first.
    pub phases: Vec<(String, f64)>,
    pub reports: usize,
    pub frames: f64,
}

/// The reports numbered `first..=last` of `rows` averaged over their frames
/// (a report's figures are ms a frame over its own frames); none without one.
pub(crate) fn card(rows: &[PhaseRow], first: u64, last: u64) -> Option<Card> {
    let rows: Vec<&PhaseRow> = rows.iter().filter(|r| (first..=last).contains(&r.report)).collect();
    let mut reports: Vec<(u64, f64)> = rows.iter().map(|r| (r.report, r.frames)).collect();
    reports.sort_by_key(|r| r.0);
    reports.dedup_by_key(|r| r.0);
    let frames: f64 = reports.iter().map(|r| r.1).sum();
    if reports.is_empty() || frames <= 0.0 {
        return None;
    }
    let mut sums: Vec<(RowKind, String, f64)> = Vec::new();
    for r in &rows {
        let weighted = r.ms * r.frames;
        match sums.iter_mut().find(|(k, n, _)| *k == r.kind && *n == r.name) {
            Some(s) => s.2 += weighted,
            None => sums.push((r.kind, r.name.clone(), weighted)),
        }
    }
    let queue = |name: &str| {
        sums.iter().find(|(k, n, _)| *k == RowKind::Queue && n == name).map_or(0.0, |s| s.2 / frames)
    };
    let mut phases: Vec<(String, f64)> =
        sums.iter().filter(|(k, _, _)| *k == RowKind::Phase).map(|(_, n, ms)| (n.clone(), ms / frames)).collect();
    phases.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Some(Card { graphics_ms: queue("graphics"), compute_ms: queue("compute"), phases, reports: reports.len(), frames })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "frame,time_ms,frame_ms,draws,ram_commit_mb,ram_working_set_mb,vram_used_mb,vram_budget_mb,shared_used_mb,ab,card_x_mb,page_faults,aim,pipe_wait_ms,pipes_made";

    fn frame(time_ms: f64, frame_ms: f64, draws: u64) -> Frame {
        Frame { time_ms, frame_ms, draws, ram_commit_mb: 9000, vram_used_mb: 7000, vram_budget_mb: 15000 }
    }

    #[test]
    fn the_columns_are_found_by_name_and_torn_lines_are_passed_over() {
        let c = Columns::from_header(HEADER).unwrap();
        let f = c.frame("12,1000.500,16.700,5200,9100,8000,7100,15200,300,0,1,0,0,0.0,0").unwrap();
        assert_eq!(f, Frame { time_ms: 1000.5, frame_ms: 16.7, draws: 5200, ram_commit_mb: 9100, vram_used_mb: 7100, vram_budget_mb: 15200 });
        assert!(c.frame("12,1000.500,16.7").is_none());
        assert!(c.frame("").is_none());
        assert!(Columns::from_header("frame,time_ms").is_none());
    }

    #[test]
    fn the_world_starts_at_the_first_frame_of_many_draws() {
        let frames = [frame(10.0, 10.0, 20), frame(20.0, 10.0, 499), frame(30.0, 10.0, 500), frame(40.0, 10.0, 30)];
        assert_eq!(world_at(&frames), Some(30.0));
        assert_eq!(world_at(&frames[..2]), None);
    }

    #[test]
    fn a_stretch_gives_its_average_lows_and_percentiles() {
        // 99 frames of 10 ms and one of 100 ms (a hitch) inside the stretch; one before it.
        let mut frames = vec![frame(0.0, 500.0, 100)];
        let mut t = 0.0;
        for i in 0..100 {
            let ms = if i == 50 { 100.0 } else { 10.0 };
            t += ms;
            frames.push(frame(t, ms, 4000 + i));
        }
        let s = stats(&frames, 0.0, t).unwrap();
        assert_eq!(s.frames, 100);
        assert!((s.ms_avg - 10.9).abs() < 1e-9, "{}", s.ms_avg);
        assert!((s.fps_avg - 1000.0 / 10.9).abs() < 1e-9);
        // The slowest 1% is the one frame of 100 ms.
        assert!((s.fps_p1_low - 10.0).abs() < 1e-9);
        assert_eq!(s.ms_p99, 10.0);
        assert_eq!(s.ms_p50, 10.0);
        assert_eq!(s.hitches, 1);
        assert_eq!(s.draws_p50, 4049);
        assert_eq!((s.vram_used_max_mb, s.vram_budget_mb, s.ram_commit_max_mb), (7000, 15000, 9000));
        assert!(stats(&frames, t, t + 10.0).is_none());
        // The lowest budget of the stretch, its unread zero lines apart.
        frames[10].vram_budget_mb = 0;
        frames[20].vram_budget_mb = 14200;
        assert_eq!(stats(&frames, 0.0, t).unwrap().vram_budget_mb, 14200);
    }

    #[test]
    fn percentiles_are_by_nearest_rank() {
        let v: Vec<u32> = (1..=200).collect();
        assert_eq!(percentile(&v, 0.99), Some(198));
        assert_eq!(percentile(&v, 0.5), Some(100));
        assert_eq!(percentile(&v, 0.0), Some(1));
        assert_eq!(percentile::<u32>(&[], 0.5), None);
    }

    #[test]
    fn phase_rows_are_read_with_commas_in_their_names() {
        let r = phase_row("3,298,phase,12.5000,3.00,4.7500,\"phase 35: gbuffer, opaque\"\n").unwrap();
        assert_eq!((r.report, r.frames, r.kind, r.ms, r.name.as_str()), (3, 298.0, RowKind::Phase, 12.5, "phase 35: gbuffer, opaque"));
        assert_eq!(phase_row("3,298,queue,30.0,0.00,0.0,\"graphics\"").unwrap().kind, RowKind::Queue);
        for bad in ["report,frames,kind,ms_per_frame,stretches_per_frame,longest_ms,name", "3,298,phase,12.5", "3,0,phase,1,1,1,\"x\"", "3,298,other,1,1,1,\"x\""] {
            assert!(phase_row(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn reports_are_averaged_over_their_frames() {
        let row = |report, frames, kind, ms, name: &str| PhaseRow { report, frames, kind, ms, name: name.to_owned() };
        let rows = [
            row(1, 100.0, RowKind::Queue, 99.0, "graphics"),
            row(2, 100.0, RowKind::Queue, 30.0, "graphics"),
            row(2, 100.0, RowKind::Queue, 5.0, "compute"),
            row(2, 100.0, RowKind::Phase, 10.0, "lighting"),
            row(2, 100.0, RowKind::Phase, 4.0, "shadows"),
            row(3, 300.0, RowKind::Queue, 34.0, "graphics"),
            row(3, 300.0, RowKind::Phase, 14.0, "lighting"),
        ];
        let c = card(&rows, 2, 3).unwrap();
        assert_eq!(c.reports, 2);
        assert!((c.graphics_ms - 33.0).abs() < 1e-9, "{}", c.graphics_ms);
        assert!((c.compute_ms - 1.25).abs() < 1e-9);
        assert_eq!(c.phases[0].0, "lighting");
        assert!((c.phases[0].1 - 13.0).abs() < 1e-9);
        assert!((c.phases[1].1 - 1.0).abs() < 1e-9);
        assert!(card(&rows, 4, 9).is_none());
    }
}
