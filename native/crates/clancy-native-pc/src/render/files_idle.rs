//! Make room for the next streaming burst from whole textures no handle uses.
//! The budget fraction is inspired by VODKA and the pressure-dependent ages by LMB.
//! The file copy worker already visits this queue in release order.

use super::super::{card, limit};
use super::{Arc, Duration, HashMap, Instant, Key, Name, OnceLock, Store, Tex, VecDeque};

const MIB: u64 = 1 << 20;
const SECOND: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(250);
const EASE: Duration = Duration::from_secs(5);
const REPORT: Duration = Duration::from_secs(15);
const MAX_RECENT: usize = 2048;
/// Windows has moved at least this much out. Lower the idle target even if the heaps have free space.
const MOVED: u64 = 128 * MIB;
const ENTRY: [u64; 5] = [0, 70, 80, 88, 100];

#[cfg(test)]
#[path = "files_idle_tests.rs"]
mod tests;

/// Opt in once at startup. Recheck the budget and the user limit on each pass.
pub(super) fn sample(room: u64, used: u64, moved: u64) -> Option<Sample> {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = ON.get_or_init(|| {
        clancy_native_core::switch::on("CLANCY_IDLE_TEXTURE_TRIM") && !crate::panels::on_wine()
    });
    if !*on || card::shares_memory() {
        return None;
    }
    enabled(limit::automatic(), card::get()?.memory, room).then_some(Sample { room, used, moved })
}

/// A falling Windows budget on the same 16 GiB card must not disable the policy.
fn enabled(auto: bool, dedicated: u64, room: u64) -> bool {
    auto && room != 0 && (15 << 30..17 << 30).contains(&dedicated)
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) room: u64,
    pub(super) used: u64,
    pub(super) moved: u64,
}

#[derive(Default)]
pub(super) struct Policy {
    tier: usize,
    easing: Option<Instant>,
    last: Option<Instant>,
    logged: Option<Instant>,
    // Last release number observed at each pass. The normal queue needs no per-entry timestamps.
    marks: VecDeque<(u64, Instant)>,
    // A bounded sample of recent evictions. Never holds resources or file data.
    recent: HashMap<Name, (Key, Instant)>,
    burst: Option<(Instant, u32)>,
    backoff: Option<Instant>,
    pub(super) hits: u64,
    quick: u64,
    trimmed: u64,
    mandatory: u64,
}

struct Plan {
    cap: u64,
    floor: u64,
    cold: Option<Duration>,
    grace: Duration,
    batch: u64,
    count: usize,
}

impl Plan {
    fn new(room: u64, tier: usize, backoff: bool) -> Self {
        let base = (room / 24).clamp(128 * MIB, 512 * MIB);
        let cap = [2 * base, 3 * base / 2, base, base, base / 2][tier];
        let floor = [cap, base, 7 * base / 8, 3 * base / 4, base / 4][tier];
        let grace = Duration::from_millis([2000, 1000, 500, 250, 0][tier]);
        let cold = [0, 60, 20, 5, 2][tier];
        let ease = backoff && tier < 4;
        Self {
            cap,
            floor,
            cold: (cold != 0 && !ease).then(|| Duration::from_secs(cold)),
            grace: if ease { grace.max(2 * SECOND) } else { grace },
            batch: [32, 48, 64, 96, 128][tier] * MIB,
            count: [64, 96, 128, 192, 256][tier],
        }
    }

    fn eligible(&self, kept: u64, age: Duration) -> bool {
        (kept > self.cap && age >= self.grace)
            || (kept > self.floor && self.cold.is_some_and(|ttl| age >= ttl))
    }
}

impl Policy {
    /// Record an upper bound on release time. Retain one mark at or before the longest age threshold.
    fn mark(&mut self, last: u64, now: Instant) {
        if self.marks.back().is_none_or(|&(n, _)| n != last) {
            self.marks.push_back((last, now));
        }
        while self
            .marks
            .get(1)
            .is_some_and(|&(_, at)| now.saturating_duration_since(at) >= 60 * SECOND)
        {
            self.marks.pop_front();
        }
    }

    fn age(&self, order: u64, now: Instant) -> Duration {
        let i = self.marks.partition_point(|&(last, _)| last < order);
        self.marks
            .get(i)
            .map_or(Duration::ZERO, |&(_, at)| now.saturating_duration_since(at))
    }

    // Only a miss for the same name and layout counts. A host snapshot may still serve it.
    pub(super) fn missed(&mut self, name: Name, key: &Key) {
        if let Some((old, at)) = self.recent.remove(&name)
            && old == *key
        {
            self.returned(at, Instant::now());
        }
    }

    fn returned(&mut self, at: Instant, now: Instant) {
        if now.saturating_duration_since(at) > EASE {
            return;
        }
        self.quick += 1;
        let (start, n) = self.burst.get_or_insert((now, 0));
        if now.saturating_duration_since(*start) >= EASE {
            *start = now;
            *n = 0;
        }
        *n += 1;
        if *n >= 8 {
            self.backoff = Some(now);
        }
    }

    fn ease(&self, now: Instant) -> bool {
        self.backoff
            .is_some_and(|at| now.saturating_duration_since(at) < 10 * SECOND)
    }

    fn update(&mut self, s: Sample, spare: u64, now: Instant) {
        // Empty ranges in file heaps can be reused without allocating new heaps.
        // A real overrun or observed displacement overrides this credit.
        let pct = if s.used >= s.room || s.moved >= MOVED {
            100
        } else {
            s.used.saturating_sub(spare).saturating_mul(100) / s.room
        };
        let wanted = ENTRY.iter().rposition(|&p| pct >= p).unwrap_or(0);
        if wanted >= self.tier {
            self.tier = wanted;
            self.easing = None;
        } else if pct + 4 > ENTRY[self.tier] {
            self.easing = None;
        } else if now.saturating_duration_since(*self.easing.get_or_insert(now)) >= EASE {
            self.tier -= 1;
            self.easing = None;
        }
    }
}

pub(super) struct Report {
    sample: Sample,
    spare: u64,
    tier: usize,
    cap: u64,
    kept: u64,
    trimmed: u64,
    mandatory: u64,
    hits: u64,
    quick: u64,
    backoff: bool,
}

impl Report {
    pub(super) fn log(self) {
        tracing::info!(
            "PC renderer: idle texture trim: tier={} used={} budget={} spare={} moved={} idle={} target={} MiB; cumulative proactive={} mandatory={} MiB reuse={} quick={} backoff={}",
            self.tier,
            self.sample.used >> 20,
            self.sample.room >> 20,
            self.spare >> 20,
            self.sample.moved >> 20,
            self.kept >> 20,
            self.cap >> 20,
            self.trimmed >> 20,
            self.mandatory >> 20,
            self.hits,
            self.quick,
            self.backoff
        );
    }
}

impl Store {
    pub(super) fn trim_idle(
        &mut self,
        sample: Option<Sample>,
        spare: u64,
        mandatory: u64,
    ) -> (Vec<Arc<Tex>>, Option<Report>) {
        let Some(s) = sample else {
            self.idle = None;
            return (Vec::new(), None);
        };
        self.trim_idle_at(s, spare, mandatory, Instant::now())
    }

    pub(super) fn trim_idle_at(
        &mut self,
        s: Sample,
        spare: u64,
        mandatory: u64,
        now: Instant,
    ) -> (Vec<Arc<Tex>>, Option<Report>) {
        let mut cold = Vec::new();
        let p = self.idle.get_or_insert_with(Box::default);
        let previous = p.tier;
        p.update(s, spare, now);
        p.mandatory += mandatory;
        let due = p
            .last
            .is_none_or(|at| now.saturating_duration_since(at) >= STEP);
        let report_due = previous != p.tier
            || p.logged
                .is_none_or(|at| now.saturating_duration_since(at) >= REPORT);
        // A mandatory pass restarts the interval even when the optional pass was already due.
        if due {
            p.mark(self.times, now);
        }
        if due || mandatory != 0 {
            p.last = Some(now);
        }
        if !due && !report_due {
            return (cold, None);
        }
        let backoff = p.ease(now);
        let plan = Plan::new(s.room, p.tier, backoff);
        if due && mandatory == 0 {
            let began = Instant::now();
            let mut bytes = 0;
            while cold.len() < plan.count && bytes < plan.batch {
                let Some((&order, &name)) = self.kept.first_key_value() else {
                    break;
                };
                if !plan.eligible(self.kept_bytes, p.age(order, now)) {
                    break;
                }
                let Some(item) = self.named.get(&name) else {
                    break;
                };
                if item.users != 0 || item.since != order {
                    break;
                }
                // Allow one oversized texture so the oldest entry cannot block the queue.
                if !cold.is_empty()
                    && (bytes + item.bytes > plan.batch
                        || began.elapsed() >= Duration::from_millis(1))
                {
                    break;
                }
                self.kept.pop_first();
                let item = self
                    .named
                    .remove(&name)
                    .expect("idle entry under books lock");
                self.kept_bytes -= item.bytes;
                bytes += item.bytes;
                self.host.clear_resident(name, &item.key);
                if p.recent.len() >= MAX_RECENT {
                    p.recent.clear();
                }
                p.recent.insert(name, (item.key, now));
                cold.push(item.tex);
            }
            p.trimmed += bytes;
        }
        let report = if report_due {
            p.logged = Some(now);
            Some(Report {
                sample: s,
                spare,
                tier: p.tier,
                cap: plan.cap,
                kept: self.kept_bytes,
                trimmed: p.trimmed,
                mandatory: p.mandatory,
                hits: p.hits,
                quick: p.quick,
                backoff,
            })
        } else {
            None
        };
        (cold, report)
    }
}
