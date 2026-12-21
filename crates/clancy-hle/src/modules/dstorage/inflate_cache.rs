//! Decoded zlib kept in the PC's memory for a while: the bytes a plain zlib
//! request (no BCPack) inflated to, so that the same request again is a copy,
//! with no read and no inflate. Turning the camera, aiming and zooming ask for
//! the same compressed blocks again within seconds, their file bytes often in
//! Windows' cache already: what is left to pay each time is the inflate, on
//! the storage workers. BCPack requests have the store on disk
//! ([`super::store`]); this is memory only and goes with the process.
//!
//! An entry is keyed by what decides its bytes, with the destination size:
//! for a file source, the open of the file (a number each open gets, so a
//! file opened again is never taken for the one before) and the source's
//! offset and size; for a memory source, the BLAKE3 of the source's bytes
//! (the title may write other bytes at the same address). A decode that
//! failed is never kept.
//!
//! How much: `CLANCY_INFLATE_CACHE_MB`, by default by the PC's memory
//! ([`default_mb`]): none under 15 GiB (a PC sold with 16 GB reports 15),
//! 192 MB to 23 GiB, 512 MB to 47 GiB, 768 MB above. Under the layer's
//! memory pressure (`clancy_gpu::memory_pressure`: Windows' commit headroom,
//! and the PC's free memory and paging a step ahead of the warning of the
//! PC's memory) it holds half while tight and nothing while critical. The
//! entries past that go when the pressure changes, from the layer's hook
//! (`clancy_gpu::on_memory_pressure`, [`pressure_changed`]) on its own
//! thread, whether requests come or not; a storage worker only keeps nothing
//! more while the pressure is above what the shards are held to.
//!
//! The budget is split over [`SHARDS`] shards, each with its own lock and at
//! most [`MOST_ENTRIES`] entries. Each lets entries go in clock order with a
//! second chance: an entry served since the hand last passed it is passed
//! over once, so the blocks the camera keeps asking for stay while a pass
//! through other data goes first. A copy being written to the title holds
//! its own reference, so letting its entry go never frees bytes in use.
//!
//! A line at info, at most once a minute while requests come, in every
//! build: what was looked up, served from memory (with the reading and
//! inflating those requests did not do), decoded, kept and let go.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use super::{MEMORY_SOURCE, Request, ZLIB};

const SHARDS: usize = 16;
const MIB: usize = 1 << 20;
/// Entries a shard holds at most, whatever their size.
const MOST_ENTRIES: usize = 4096;
/// Destination sizes kept: smaller ones are cheap to inflate, larger ones
/// would push many others out.
const SMALLEST: u32 = 4096;
const LARGEST: u32 = 4 << 20;
/// The most `CLANCY_INFLATE_CACHE_MB` is taken as, whatever the PC's memory
/// ([`most_mb`]).
const MOST_MB: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    File { open: u64, offset: u64, bytes: u32 },
    Memory([u8; 32]),
}

/// What decides an entry's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    source: Source,
    size: u32,
}

struct Entry {
    bytes: Arc<Vec<u8>>,
    /// What reading and inflating it took, ns: what a hit does not spend.
    decode_ns: u64,
    /// Served since the clock's hand last passed it.
    served: bool,
}

/// What a [`Shard::put`] did.
#[derive(Debug, PartialEq, Eq)]
enum Put {
    /// Kept, after letting this many go.
    Kept(u64),
    /// Another worker kept the same key first: the first stays.
    Had,
    /// Larger than the shard may hold now.
    TooLarge,
}

#[derive(Default)]
struct Shard {
    /// Bytes of the entries held.
    used: usize,
    /// The clock: one place per entry held, the hand at the front.
    order: VecDeque<Key>,
    entries: HashMap<Key, Entry>,
}

impl Shard {
    fn get(&mut self, key: &Key) -> Option<(Arc<Vec<u8>>, u64)> {
        let entry = self.entries.get_mut(key)?;
        entry.served = true;
        Some((entry.bytes.clone(), entry.decode_ns))
    }

    /// Lets entries go in clock order until `room` more bytes fit in `limit`
    /// (and, with `room`, one more entry); how many went.
    fn make_room(&mut self, room: usize, limit: usize) -> u64 {
        let mut gone = 0;
        while self.used + room > limit || (room > 0 && self.order.len() >= MOST_ENTRIES) {
            let Some(key) = self.order.pop_front() else { break };
            let Some(entry) = self.entries.get_mut(&key) else { continue };
            if std::mem::take(&mut entry.served) {
                self.order.push_back(key);
            } else if let Some(entry) = self.entries.remove(&key) {
                self.used -= entry.bytes.len();
                gone += 1;
            }
        }
        gone
    }

    fn put(&mut self, key: Key, bytes: Arc<Vec<u8>>, decode_ns: u64, limit: usize) -> Put {
        let cost = bytes.len();
        if cost == 0 || cost > limit {
            return Put::TooLarge;
        }
        if self.entries.contains_key(&key) {
            return Put::Had;
        }
        let gone = self.make_room(cost, limit);
        self.order.push_back(key);
        self.used += cost;
        self.entries.insert(key, Entry { bytes, decode_ns, served: false });
        Put::Kept(gone)
    }
}

/// The shards and their budget.
struct Cache {
    shards: [Mutex<Shard>; SHARDS],
    /// Bytes in all at no pressure.
    budget: usize,
    /// The pressure the shards were last held to (`clancy_gpu::memory_pressure`).
    pressure: AtomicU8,
    /// Since when they are held to it, in [`seconds`].
    since: AtomicU64,
}

impl Cache {
    /// A cache of `budget` bytes, held to `pressure` from the start.
    fn new(budget: usize, pressure: u8) -> Cache {
        Cache {
            shards: std::array::from_fn(|_| Mutex::default()),
            budget,
            pressure: AtomicU8::new(pressure),
            since: AtomicU64::new(seconds()),
        }
    }

    /// What a shard may hold at `pressure`: its part of the budget, half of
    /// it while tight, none while critical.
    fn shard_limit(&self, pressure: u8) -> usize {
        let limit = self.budget / SHARDS;
        match pressure {
            0 => limit,
            1 => limit / 2,
            _ => 0,
        }
    }

    fn shard(&self, key: &Key) -> &Mutex<Shard> {
        let seed = match key.source {
            Source::File { open, offset, bytes } => {
                offset ^ open.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ u64::from(bytes).rotate_left(32)
            }
            Source::Memory(hash) => u64::from_le_bytes(hash[..8].try_into().unwrap_or_default()),
        };
        let seed = (seed ^ u64::from(key.size)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        &self.shards[(seed >> 60) as usize % SHARDS]
    }

    fn get(&self, key: &Key) -> Option<(Arc<Vec<u8>>, u64)> {
        self.shard(key).lock().unwrap_or_else(|e| e.into_inner()).get(key)
    }

    /// Keeps `bytes` within the limit the shards are held to. With the
    /// pressure `now` above that, nothing is kept: the hook
    /// ([`pressure_changed`]) holds the shards to the new limit, off the
    /// storage workers, and a worker never lets many entries go at once.
    fn put(&self, key: Key, bytes: Arc<Vec<u8>>, decode_ns: u64, now: u8) -> Put {
        let mut shard = self.shard(&key).lock().unwrap_or_else(|e| e.into_inner());
        // Read under the lock: `trim` sets it before it takes the shards, so
        // nothing is kept past the new limit after its pass.
        let held = self.pressure.load(Relaxed);
        if now > held {
            return Put::TooLarge;
        }
        shard.put(key, bytes, decode_ns, self.shard_limit(held))
    }

    /// The limit a look at the pressure `now` keys requests within: the
    /// lower of the one the shards are held to and the one `now` asks for.
    fn look_limit(&self, now: u8) -> usize {
        self.shard_limit(now.max(self.pressure.load(Relaxed)))
    }

    /// Holds the shards to `pressure` if it rose since they were held to
    /// one; how many entries and bytes went. From the hook alone.
    fn trim(&self, pressure: u8) -> (u64, usize) {
        if self.pressure.load(Relaxed) == pressure {
            return (0, 0);
        }
        let was = self.pressure.swap(pressure, Relaxed);
        self.since.store(seconds(), Relaxed);
        if pressure <= was {
            return (0, 0);
        }
        let limit = self.shard_limit(pressure);
        self.shards.iter().fold((0, 0), |(gone, freed), s| {
            let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
            let before = s.used;
            let n = s.make_room(0, limit);
            (gone + n, freed + (before - s.used))
        })
    }

    /// Bytes and entries held.
    fn held(&self) -> (usize, usize) {
        self.shards.iter().fold((0, 0), |(bytes, n), s| {
            let s = s.lock().unwrap_or_else(|e| e.into_inner());
            (bytes + s.used, n + s.entries.len())
        })
    }
}

/// Why the size is what it is, for the start line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Asked,
    /// Asked for more than [`most_mb`].
    Capped,
    PcMemory,
    Unreadable,
}

/// The MB kept by default on a PC with `ram_gib` of memory (rounded down,
/// as `GlobalMemoryStatusEx` gives it: a 16 GB PC reports 15). None under
/// 15 GiB: those PCs run close to Windows' commit limit with the game alone.
fn default_mb(ram_gib: Option<u64>) -> usize {
    match ram_gib {
        Some(48..) => 768,
        Some(24..) => 512,
        Some(15..) => 192,
        _ => 0,
    }
}

/// The most MB kept when asked for, on a PC with `ram_gib` of memory: a
/// twentieth of it, at least 1 GB (also with the memory not known), at most
/// [`MOST_MB`]. That is the free memory under which the warning of the PC's
/// memory shows, and the most a holder may let go without leaving, by that
/// alone, the pressure that made it let go: with more (2 GB on a PC of 16 to
/// 32 GB) the cache emptied, the pressure went, and it filled again.
fn most_mb(ram_gib: Option<u64>) -> usize {
    let twentieth = usize::try_from(ram_gib.unwrap_or(0).saturating_mul(1024) / 20).unwrap_or(MOST_MB);
    twentieth.clamp(1024, MOST_MB)
}

/// `CLANCY_INFLATE_CACHE_MB` as `asked` on a PC with `ram_gib`: a whole
/// number of MB (`0`: off; at most [`most_mb`]), else [`default_mb`].
fn decide_mb(asked: Option<&str>, ram_gib: Option<u64>) -> (usize, Why) {
    match asked.map(str::trim).filter(|v| !v.is_empty()) {
        None => (default_mb(ram_gib), Why::PcMemory),
        Some(v) => match v.parse::<u64>() {
            Ok(mb) => {
                let (mb, most) = (usize::try_from(mb).unwrap_or(usize::MAX), most_mb(ram_gib));
                if mb > most { (most, Why::Capped) } else { (mb, Why::Asked) }
            }
            Err(_) => (default_mb(ram_gib), Why::Unreadable),
        },
    }
}

/// The cache, made at the first request; `None`: off.
fn cache() -> Option<&'static Cache> {
    static CACHE: OnceLock<Option<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let asked = std::env::var("CLANCY_INFLATE_CACHE_MB").ok();
            // Tests go through the cache whatever the memory of the PC that runs them.
            let ram_gib = if cfg!(test) { Some(64) } else { super::total_ram_gib() };
            let (mb, why) = decide_mb(asked.as_deref(), ram_gib);
            if why == Why::Unreadable {
                tracing::warn!(value = asked.as_deref().unwrap_or(""), "dstorage: CLANCY_INFLATE_CACHE_MB is not a number of MB; the default for this PC's memory is used");
            }
            tracing::info!(
                mb,
                ram_gib = ?ram_gib,
                why = match why {
                    Why::Asked => "asked",
                    Why::Capped => "asked for more; held to a twentieth of the PC's memory (1 to 2 GB)",
                    Why::PcMemory | Why::Unreadable => "by the PC's memory (none under 15 GiB)",
                },
                "dstorage: decoded zlib kept in memory for requests asked again (CLANCY_INFLATE_CACHE_MB; half while \
                 Windows' commit headroom or the PC's free memory is tight, none while critical)"
            );
            if mb == 0 {
                return None;
            }
            clancy_gpu::on_memory_pressure(pressure_changed);
            Some(Cache::new(mb * MIB, clancy_gpu::memory_pressure()))
        })
        .as_ref()
}

/// The layer's hook (`clancy_gpu::on_memory_pressure`), on its own thread a
/// second or so after the pressure changed: holds the shards to the new
/// level at once, requests or none (none while critical).
fn pressure_changed(pressure: u8) {
    let Some(cache) = cache() else { return };
    let (gone, freed) = cache.trim(pressure);
    count(&LET_GO, gone);
    if gone > 0 {
        let (held, entries) = cache.held();
        tracing::info!(
            pressure,
            gone,
            freed_mb = freed >> 20,
            held_mb = held >> 20,
            entries,
            "dstorage: memory pressure; decoded zlib kept in memory let go (half while tight, all while critical)"
        );
    }
}

/// The key of `request` if it may be kept within a shard's `limit`: plain
/// zlib from a file or from memory, of a destination size kept.
fn key_of(request: &Request, limit: usize) -> Option<Key> {
    if request.options != ZLIB && request.options != (ZLIB | MEMORY_SOURCE) {
        return None;
    }
    let size = request.destination_size;
    if !(SMALLEST..=LARGEST).contains(&size)
        || size as usize > limit
        || request.source_size == 0
        || request.source.is_null()
        || request.destination.is_null()
    {
        return None;
    }
    let source = if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `source_size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast::<u8>(), request.source_size as usize) };
        Source::Memory(*blake3::hash(bytes).as_bytes())
    } else {
        // SAFETY: a file object we created; `QueuedRequest` holds a reference
        // on it until the request finishes.
        let file = &unsafe { &*request.source.cast::<super::Instance<super::File>>() }.state;
        Source::File { open: file.open, offset: request.offset, bytes: request.source_size }
    };
    Some(Key { source, size })
}

/// What the cache has for a request.
pub(super) enum Reuse {
    /// Its bytes, to copy to the destination; then [`Hit::served`].
    Hit(Hit),
    /// Not held: decode it, then [`keep`] the bytes with this key.
    Miss(Key),
}

pub(super) struct Hit {
    pub(super) bytes: Arc<Vec<u8>>,
    decode_ns: u64,
    from: Instant,
}

impl Hit {
    /// The bytes are in the destination.
    pub(super) fn served(&self) {
        count(&HITS, 1);
        count(&HIT_BYTES, self.bytes.len() as u64);
        count(&SAVED_NS, self.decode_ns);
        count(&HIT_NS, ns_since(self.from));
    }
}

/// The cache's answer for `request`; `None`: off, or not a request it keeps.
pub(super) fn look(request: &Request) -> Option<Reuse> {
    let cache = cache()?;
    let from = Instant::now();
    // Before the key: while critical no request has one, and the line says so.
    minute(cache);
    let key = key_of(request, cache.look_limit(clancy_gpu::memory_pressure()))?;
    count(&LOOKS, 1);
    let found = cache.get(&key);
    count(&LOOK_NS, ns_since(from));
    Some(match found {
        Some((bytes, decode_ns)) => Reuse::Hit(Hit { bytes, decode_ns, from }),
        None => {
            count(&MISSES, 1);
            Reuse::Miss(key)
        }
    })
}

/// Keeps the bytes a missed request decoded to, which took `decode_ns`.
pub(super) fn keep(key: Key, bytes: Vec<u8>, decode_ns: u64) {
    let Some(cache) = cache() else { return };
    let len = bytes.len() as u64;
    match cache.put(key, Arc::new(bytes), decode_ns, clancy_gpu::memory_pressure()) {
        Put::Kept(gone) => {
            count(&KEPT, 1);
            count(&KEPT_BYTES, len);
            count(&LET_GO, gone);
        }
        Put::Had => {}
        Put::TooLarge => count(&NOT_KEPT, 1),
    }
}

fn ns_since(from: Instant) -> u64 {
    u64::try_from(from.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

// Counts since the last minute's line.
static LOOKS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static HIT_BYTES: AtomicU64 = AtomicU64::new(0);
static SAVED_NS: AtomicU64 = AtomicU64::new(0);
static HIT_NS: AtomicU64 = AtomicU64::new(0);
static LOOK_NS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static KEPT: AtomicU64 = AtomicU64::new(0);
static KEPT_BYTES: AtomicU64 = AtomicU64::new(0);
static NOT_KEPT: AtomicU64 = AtomicU64::new(0);
static LET_GO: AtomicU64 = AtomicU64::new(0);
/// Seconds from the first look to the last line.
static LINE_AT: AtomicU64 = AtomicU64::new(0);

fn count(counter: &AtomicU64, n: u64) {
    if n > 0 {
        counter.fetch_add(n, Relaxed);
    }
}

/// Seconds since the first call.
fn seconds() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}

/// What the cache holds at `pressure`, for the minute's line.
fn holds(pressure: u8) -> &'static str {
    match pressure {
        0 => "room: all of it",
        1 => "tight: half",
        _ => "critical: none",
    }
}

/// The minute's line, from a worker's look once a minute has passed since
/// the last.
fn minute(cache: &Cache) {
    let now = seconds();
    let last = LINE_AT.load(Relaxed);
    if now < last + 60 || LINE_AT.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let (held, entries) = cache.held();
    let mb = |b: u64| b as f64 / 1e6;
    let ms = |ns: u64| ns as f64 / 1e6;
    let pressure = cache.pressure.load(Relaxed);
    tracing::info!(
        "dstorage: decoded zlib kept in memory ({} of {} MB, {entries} entries; memory pressure {pressure} ({}) for \
         {} s): in the last {} s, \
         {} looked up, {} served from memory ({:.1} MB; {:.0} ms of reading and inflating not spent, {:.0} ms \
         copying), {} decoded, {} kept ({:.1} MB), {} let go, {} not kept (too large, or the pressure rose); \
         {:.0} ms looking up",
        held >> 20,
        cache.budget >> 20,
        holds(pressure),
        now.saturating_sub(cache.since.load(Relaxed)),
        now - last,
        take(&LOOKS),
        take(&HITS),
        mb(take(&HIT_BYTES)),
        ms(take(&SAVED_NS)),
        ms(take(&HIT_NS)),
        take(&MISSES),
        take(&KEPT),
        mb(take(&KEPT_BYTES)),
        take(&LET_GO),
        take(&NOT_KEPT),
        ms(take(&LOOK_NS)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(i: u64) -> Key {
        Key { source: Source::File { open: i, offset: 0, bytes: 4 }, size: 8 }
    }

    fn bytes(v: u8, n: usize) -> Arc<Vec<u8>> {
        Arc::new(vec![v; n])
    }

    /// The shard's own bookkeeping agrees with what it holds.
    fn consistent(s: &Shard, limit: usize) {
        assert!(s.used <= limit, "{} over {limit}", s.used);
        assert_eq!(s.used, s.entries.values().map(|e| e.bytes.len()).sum::<usize>());
        assert_eq!(s.order.len(), s.entries.len());
        assert!(s.entries.len() <= MOST_ENTRIES);
    }

    #[test]
    fn the_clock_keeps_served_entries_and_a_copy_in_use_outlives_its_entry() {
        let mut s = Shard::default();
        for i in 0..2 {
            assert_eq!(s.put(key(i), bytes(i as u8, 8), 5, 16), Put::Kept(0));
        }
        let (held, ns) = s.get(&key(0)).unwrap();
        assert_eq!(ns, 5);
        // Room for one more: key 1 (not served) goes, key 0 gets its second chance.
        assert_eq!(s.put(key(2), bytes(2, 8), 0, 16), Put::Kept(1));
        assert!(s.get(&key(1)).is_none());
        assert!(s.get(&key(0)).is_some());
        for i in 3..9 {
            s.put(key(i), bytes(i as u8, 8), 0, 16);
            consistent(&s, 16);
        }
        assert_eq!(held.as_slice(), &[0; 8]);
        assert_eq!(s.used, 16);
    }

    #[test]
    fn the_same_key_twice_is_charged_once_and_the_first_bytes_stay() {
        let mut s = Shard::default();
        assert_eq!(s.put(key(1), bytes(3, 8), 0, 8), Put::Kept(0));
        for _ in 0..3 {
            assert_eq!(s.put(key(1), bytes(4, 8), 0, 8), Put::Had);
        }
        assert_eq!((s.used, s.order.len()), (8, 1));
        assert_eq!(s.get(&key(1)).unwrap().0.as_slice(), &[3; 8]);
        // Larger than the shard: refused, and what it holds stays.
        assert_eq!(s.put(key(3), bytes(0, 9), 0, 8), Put::TooLarge);
        assert!(s.get(&key(1)).is_some());
        assert_eq!(s.put(key(4), Arc::new(Vec::new()), 0, 8), Put::TooLarge);
    }

    #[test]
    fn a_shard_never_holds_more_than_its_limit_nor_its_most_entries() {
        let mut s = Shard::default();
        let limit = 1000;
        for i in 0..500u64 {
            s.put(key(i), bytes(1, 1 + (i as usize * 37) % 300), 0, limit);
            if i % 3 == 0 {
                let _ = s.get(&key(i / 2));
            }
            consistent(&s, limit);
        }
        let mut s = Shard::default();
        for i in 0..(MOST_ENTRIES as u64 + 50) {
            s.put(key(i), bytes(1, 1), 0, usize::MAX / 2);
        }
        assert_eq!(s.entries.len(), MOST_ENTRIES);
        consistent(&s, usize::MAX / 2);
    }

    #[test]
    fn pressure_holds_the_cache_to_half_then_to_nothing() {
        let cache = Cache::new(SHARDS * 64, 0);
        for i in 0..400 {
            cache.put(key(i), bytes(1, 8), 0, 0);
        }
        let full = cache.held().0;
        assert!(full <= SHARDS * 64 && full > SHARDS * 32, "{full}");
        // The pressure rose and the hook has not run yet: a worker keeps
        // nothing more, and lets nothing go itself; a look keys to the half.
        assert_eq!(cache.put(key(1000), bytes(1, 8), 0, 1), Put::TooLarge);
        assert_eq!(cache.held().0, full);
        assert_eq!(cache.look_limit(1), SHARDS * 32 / SHARDS);
        let (gone, freed) = cache.trim(1);
        assert!(gone > 0 && freed == full - cache.held().0, "{gone} {freed}");
        assert!(cache.held().0 <= SHARDS * 32);
        // The same pressure again trims nothing; a put keeps to the half.
        assert_eq!(cache.trim(1), (0, 0));
        for i in 400..800 {
            cache.put(key(i), bytes(1, 8), 0, 1);
        }
        assert!(cache.held().0 <= SHARDS * 32);
        cache.trim(2);
        assert_eq!(cache.held(), (0, 0));
        assert_eq!(cache.look_limit(0), 0);
        assert_eq!(cache.put(key(1), bytes(1, 8), 0, 2), Put::TooLarge);
        // Back to normal: the whole budget again, nothing trimmed on the way down.
        assert_eq!(cache.trim(0), (0, 0));
        assert!(matches!(cache.put(key(1), bytes(1, 8), 0, 0), Put::Kept(_)));
    }

    #[test]
    fn workers_side_by_side_keep_every_shard_within_its_limit() {
        let cache = Arc::new(Cache::new(SHARDS * 4096, 0));
        let threads: Vec<_> = (0..8u64)
            .map(|t| {
                let cache = cache.clone();
                std::thread::spawn(move || {
                    let mut hits = 0;
                    for i in 0..4000u64 {
                        // Half the keys shared between threads, half each thread's own.
                        let k = if i % 2 == 0 { key(i % 512) } else { key(10_000 * (t + 1) + i) };
                        match cache.get(&k) {
                            Some((b, _)) => {
                                assert!(b.iter().all(|&x| x == (b.len() % 251) as u8));
                                hits += 1;
                            }
                            None => {
                                let n = 64 + (i as usize * 13) % 900;
                                let n = if i % 2 == 0 { 64 + (i as usize % 512) } else { n };
                                cache.put(k, bytes((n % 251) as u8, n), 1, 0);
                            }
                        }
                    }
                    hits
                })
            })
            .collect();
        let hits: u64 = threads.into_iter().map(|t| t.join().unwrap()).sum();
        assert!(hits > 0);
        let limit = cache.shard_limit(0);
        for s in &cache.shards {
            consistent(&s.lock().unwrap(), limit);
        }
    }

    #[test]
    fn the_size_goes_by_the_pc_memory_unless_asked() {
        assert_eq!(default_mb(None), 0);
        assert_eq!(default_mb(Some(7)), 0);
        assert_eq!(default_mb(Some(11)), 0);
        assert_eq!(default_mb(Some(14)), 0);
        assert_eq!(default_mb(Some(15)), 192);
        assert_eq!(default_mb(Some(23)), 192);
        assert_eq!(default_mb(Some(31)), 512);
        assert_eq!(default_mb(Some(63)), 768);
        assert_eq!(decide_mb(None, Some(31)), (512, Why::PcMemory));
        assert_eq!(decide_mb(Some(" "), Some(7)), (0, Why::PcMemory));
        assert_eq!(decide_mb(Some("0"), Some(63)), (0, Why::Asked));
        assert_eq!(decide_mb(Some("64"), Some(7)), (64, Why::Asked));
        // Asked for more than a twentieth of the memory (1 GB at least): held to that.
        assert_eq!(decide_mb(Some("99999"), Some(7)), (1024, Why::Capped));
        assert_eq!(decide_mb(Some("2048"), Some(15)), (1024, Why::Capped));
        assert_eq!(decide_mb(Some("2048"), Some(31)), (1587, Why::Capped));
        assert_eq!(decide_mb(Some("2048"), Some(63)), (2048, Why::Asked));
        assert_eq!(decide_mb(Some("99999"), Some(63)), (MOST_MB, Why::Capped));
        assert_eq!(decide_mb(Some("1024"), None), (1024, Why::Asked));
        for gib in 0..=256 {
            assert!(default_mb(Some(gib)) <= most_mb(Some(gib)));
        }
        assert_eq!(decide_mb(Some("lots"), Some(15)), (192, Why::Unreadable));
    }

    fn memory_request(source: &[u8], options: u64, size: u32) -> Request {
        Request {
            options,
            destination: 0x1000 as *mut std::ffi::c_void,
            _page_offset: 0,
            destination_size: size,
            source: source.as_ptr().cast(),
            offset: 0,
            source_size: source.len() as u32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    #[test]
    fn only_plain_zlib_of_a_kept_size_is_looked_up_and_memory_goes_by_its_bytes() {
        let a = [1u8; 32];
        let mut b = [1u8; 32];
        let ka = key_of(&memory_request(&a, ZLIB | MEMORY_SOURCE, 8192), MIB).unwrap();
        assert_eq!(key_of(&memory_request(&b, ZLIB | MEMORY_SOURCE, 8192), MIB), Some(ka));
        b[31] = 2;
        assert_ne!(key_of(&memory_request(&b, ZLIB | MEMORY_SOURCE, 8192), MIB), Some(ka));
        // Another destination size is another entry.
        assert_ne!(key_of(&memory_request(&a, ZLIB | MEMORY_SOURCE, 8193), MIB), Some(ka));
        // BCPack (with or without zlib), plain copies, sizes out of range, over the limit.
        assert!(key_of(&memory_request(&a, ZLIB | MEMORY_SOURCE | (3 << 1), 8192), MIB).is_none());
        assert!(key_of(&memory_request(&a, MEMORY_SOURCE, 8192), MIB).is_none());
        assert!(key_of(&memory_request(&a, ZLIB | MEMORY_SOURCE, 4095), MIB).is_none());
        assert!(key_of(&memory_request(&a, ZLIB | MEMORY_SOURCE, LARGEST + 1), usize::MAX).is_none());
        assert!(key_of(&memory_request(&a, ZLIB | MEMORY_SOURCE, 8192), 8191).is_none());
        assert!(key_of(&memory_request(&[], ZLIB | MEMORY_SOURCE, 8192), MIB).is_none());
    }

    #[test]
    fn file_keys_tell_opens_offsets_and_lengths_apart() {
        let k = |open, offset, bytes| Key { source: Source::File { open, offset, bytes }, size: 8192 };
        assert_ne!(k(1, 0, 4), k(2, 0, 4));
        assert_ne!(k(1, 0, 4), k(1, 65536, 4));
        assert_ne!(k(1, 0, 4), k(1, 0, 5));
        assert_eq!(k(1, 0, 4), k(1, 0, 4));
    }
}
