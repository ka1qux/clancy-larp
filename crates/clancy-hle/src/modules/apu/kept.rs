//! Decoded Opus kept by the packets that led to it (`CLANCY_OPUS_CACHE`, on
//! by default on a weak processor only, `clancy_core::processors::weak`).
//!
//! The title plays the same sounds again and again, each from a decoder it
//! has just reset, so most packets come after exactly the packets that came
//! before them the last time. A decoder's state is a function of the
//! packets it was given since it was made or reset, nothing else, so the
//! samples a packet gives after the same packets are the same, bit for bit.
//!
//! Each decoder carries a chain: a hash of every packet it was given since
//! its reset. A decoded packet's samples are kept under the chain it leads
//! to, with the chain before it and its bytes; a later packet whose chain
//! before and bytes are the same takes those samples and is not decoded.
//! The decoder's real state then lags behind its chain: the packets taken
//! from the store wait on the decoder, and are decoded (samples thrown
//! away) before its next real decode, in their order. A sound that plays as
//! it played before is not decoded at all; one that departs pays for the
//! packets before the departure once, where it departs.
//!
//! At most [`BUDGET`] bytes are kept, the oldest given up first.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, OnceLock};

use opus_pure::OpusDecoder;

/// The switch.
const SWITCH: &str = "CLANCY_OPUS_CACHE";

/// The most bytes kept: packets, samples and an entry's own size.
const BUDGET: usize = 64 << 20;

/// The most packets a decoder lets wait ([`Decoder::behind`]); past it the
/// next packet is decoded, the waiting ones first.
const BEHIND_MOST: usize = 4096;

/// An entry's size besides its packet and samples, counted against [`BUDGET`].
const ENTRY_OVERHEAD: usize = 96;

/// Whether the store is used, read once.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = clancy_core::processors::on_when_weak(SWITCH);
        if on {
            tracing::info!(
                mb = BUDGET >> 20,
                "audio decoder: decoded Opus kept by the packets before it ({SWITCH}; 0 turns it off)"
            );
        }
        on
    })
}

/// A stream's Opus decoder, with the store's chain.
pub(super) struct Decoder {
    inner: OpusDecoder,
    sample_rate: i32,
    /// Every packet given since the decoder was made or reset, hashed.
    chain: u64,
    /// Packets whose samples came from the store, not decoded yet, with
    /// the frame size each was asked with.
    behind: Vec<(Box<[u8]>, usize)>,
    /// Whether this decoder uses the store ([`on`], read when made).
    kept: bool,
}

impl Decoder {
    pub(super) fn new(sample_rate: i32, channels: usize) -> opus_pure::Result<Decoder> {
        Decoder::with_store(sample_rate, channels, on())
    }

    fn with_store(sample_rate: i32, channels: usize, kept: bool) -> opus_pure::Result<Decoder> {
        let inner = OpusDecoder::new(sample_rate, channels)?;
        Ok(Decoder { chain: first_chain(sample_rate, channels), inner, sample_rate, behind: Vec::new(), kept })
    }

    pub(super) fn channels(&self) -> usize {
        self.inner.channels()
    }

    /// Back to as made: the chain too, and the packets waiting dropped.
    pub(super) fn reset_state(&mut self) -> opus_pure::Result<()> {
        self.chain = first_chain(self.sample_rate, self.inner.channels());
        self.behind.clear();
        self.inner.reset_state()
    }

    /// Decodes `packet` into `pcm` as [`OpusDecoder::decode`] does (the
    /// frames given), or gives the samples kept for the same chain.
    pub(super) fn decode(&mut self, packet: &[u8], frame_size: usize, pcm: &mut [f32]) -> opus_pure::Result<usize> {
        if !self.kept {
            return self.inner.decode(packet, frame_size, pcm);
        }
        let channels = self.inner.channels();
        let next = next_chain(self.chain, packet, frame_size);
        if self.behind.len() < BEHIND_MOST
            && let Some(frames) = STORE.lock().unwrap_or_else(|e| e.into_inner()).take(next, self.chain, packet, pcm)
        {
            self.behind.push((packet.into(), frame_size));
            self.chain = next;
            COUNTS[0].fetch_add(1, Relaxed);
            return Ok(frames);
        }
        if !self.behind.is_empty() {
            let behind = std::mem::take(&mut self.behind);
            let mut scratch = Vec::new();
            for (p, size) in &behind {
                // Each was decoded once in this very state before, when its
                // samples were kept: the same outcome.
                scratch.resize(size * channels, 0.0);
                let _ = self.inner.decode(p, *size, &mut scratch);
            }
            COUNTS[2].fetch_add(behind.len() as u64, Relaxed);
        }
        let frames = match self.inner.decode(packet, frame_size, pcm) {
            Ok(frames) => frames,
            Err(e) => {
                // A refused packet may have moved the decoder: a chain no
                // decode is kept under.
                self.chain = next_chain(next, b"refused", usize::MAX);
                return Err(e);
            }
        };
        let samples = (frames * channels).min(pcm.len());
        let given = STORE.lock().unwrap_or_else(|e| e.into_inner()).keep(next, self.chain, packet, frames, &pcm[..samples]);
        COUNTS[3].fetch_add(given, Relaxed);
        self.chain = next;
        if (COUNTS[1].fetch_add(1, Relaxed) + 1).is_multiple_of(8192) {
            said();
        }
        Ok(frames)
    }
}

/// The chain of a decoder given no packet yet.
fn first_chain(sample_rate: i32, channels: usize) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ("opus", sample_rate, channels).hash(&mut h);
    h.finish()
}

/// The chain after `packet`, decoded for `frame_size` frames, from `chain`.
fn next_chain(chain: u64, packet: &[u8], frame_size: usize) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (chain, frame_size, packet).hash(&mut h);
    h.finish()
}

/// A packet's samples, kept under the chain it leads to.
struct Entry {
    /// The chain before the packet.
    before: u64,
    packet: Box<[u8]>,
    frames: usize,
    samples: Box<[f32]>,
}

impl Entry {
    fn size(&self) -> usize {
        self.packet.len() + self.samples.len() * size_of::<f32>() + ENTRY_OVERHEAD
    }
}

/// The kept samples, by chain, and the order they were kept in.
struct Store {
    entries: HashMap<u64, Entry>,
    order: VecDeque<u64>,
    bytes: usize,
    budget: usize,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store::new(BUDGET)));

/// Since the start: packets given from the store, packets decoded, packets
/// decoded again to bring a decoder up to its chain, entries given up for
/// room.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

impl Store {
    fn new(budget: usize) -> Store {
        Store { entries: HashMap::new(), order: VecDeque::new(), bytes: 0, budget }
    }

    /// The frames of the samples kept under `chain` after `before` and
    /// `packet`, written to the start of `pcm`; `None` when none are kept
    /// (or `pcm` cannot hold them).
    fn take(&self, chain: u64, before: u64, packet: &[u8], pcm: &mut [f32]) -> Option<usize> {
        let e = self.entries.get(&chain)?;
        if e.before != before || *e.packet != *packet || e.samples.len() > pcm.len() {
            return None;
        }
        pcm[..e.samples.len()].copy_from_slice(&e.samples);
        Some(e.frames)
    }

    /// Keeps `samples` (`frames` frames) under `chain`, after `before` and
    /// `packet`: the entries given up for room.
    fn keep(&mut self, chain: u64, before: u64, packet: &[u8], frames: usize, samples: &[f32]) -> u64 {
        let entry = Entry { before, packet: packet.into(), frames, samples: samples.into() };
        let size = entry.size();
        if size > self.budget {
            return 0;
        }
        match self.entries.insert(chain, entry) {
            Some(old) => self.bytes -= old.size(),
            None => self.order.push_back(chain),
        }
        self.bytes += size;
        let mut given = 0;
        while self.bytes > self.budget
            && let Some(oldest) = self.order.pop_front()
        {
            if let Some(e) = self.entries.remove(&oldest) {
                self.bytes -= e.size();
                given += 1;
            }
        }
        given
    }
}

/// The counts in the log, now and then.
fn said() {
    let [from_store, decoded, again, given] = COUNTS.each_ref().map(|c| c.load(Relaxed));
    let bytes = STORE.lock().unwrap_or_else(|e| e.into_inner()).bytes;
    tracing::info!(
        from_store,
        decoded,
        decoded_again = again,
        given_up = given,
        kept_mb = bytes >> 20,
        "audio decoder: Opus packets given from the store since the start ({SWITCH})"
    );
}

#[cfg(test)]
mod tests {
    use super::{Decoder, Store};
    use opus_pure::{Application, OpusEncoder};

    /// `n` packets of 20 ms of a tone that moves, from a fresh encoder.
    fn packets(channels: usize, n: usize, pitch: f32) -> Vec<Vec<u8>> {
        let mut encoder = OpusEncoder::new(48_000, channels, Application::Audio).unwrap();
        (0..n)
            .map(|k| {
                let frame: Vec<f32> = (0..960 * channels)
                    .map(|i| {
                        let t = (k * 960 + i / channels) as f32 / 48_000.0;
                        (t * (pitch + 40.0 * k as f32) * std::f32::consts::TAU).sin() * 0.4
                    })
                    .collect();
                let mut out = [0u8; 1500];
                let len = encoder.encode(&frame, 960, &mut out).unwrap();
                out[..len].to_vec()
            })
            .collect()
    }

    fn run(d: &mut Decoder, p: &[u8]) -> Vec<u32> {
        let mut pcm = vec![0f32; super::super::MAX_FRAMES * d.channels()];
        let n = d.decode(p, super::super::MAX_FRAMES, &mut pcm).unwrap();
        pcm[..n * d.channels()].iter().map(|s| s.to_bits()).collect()
    }

    #[test]
    fn the_store_gives_what_a_decode_gives() {
        for channels in [1usize, 2] {
            let sound = packets(channels, 12, 330.0);
            let other = packets(channels, 4, 523.0);
            // Plays: the sound, again, again departing after five packets,
            // and the sound after a reset with the other sound's first.
            let mut plays: Vec<Vec<&[u8]>> = vec![sound.iter().map(Vec::as_slice).collect(); 2];
            plays.push(sound[..5].iter().chain(&other).chain(&sound[5..]).map(Vec::as_slice).collect());
            plays.push(other[..1].iter().chain(&sound).map(Vec::as_slice).collect());
            plays.push(sound.iter().map(Vec::as_slice).collect());
            let mut kept = Decoder::with_store(48_000, channels, true).unwrap();
            let mut plain = Decoder::with_store(48_000, channels, false).unwrap();
            let before = super::COUNTS[0].load(std::sync::atomic::Ordering::Relaxed);
            for play in &plays {
                kept.reset_state().unwrap();
                plain.reset_state().unwrap();
                for p in play {
                    assert_eq!(run(&mut kept, p), run(&mut plain, p), "{channels} channel(s)");
                }
            }
            assert!(super::COUNTS[0].load(std::sync::atomic::Ordering::Relaxed) > before, "some came from the store");
        }
    }

    #[test]
    fn the_store_gives_the_oldest_up_for_room() {
        let mut store = Store::new(3 * (4 + 8 * 4 + super::ENTRY_OVERHEAD));
        for chain in 0..5u64 {
            store.keep(chain + 100, chain, &[1, 2, 3, 4], 4, &[0.5; 8]);
        }
        assert_eq!(store.entries.len(), 3);
        let mut pcm = [0f32; 16];
        assert_eq!(store.take(100, 0, &[1, 2, 3, 4], &mut pcm), None, "the oldest went");
        assert_eq!(store.take(104, 4, &[1, 2, 3, 4], &mut pcm), Some(4));
        // Another chain before, or other bytes: nothing.
        assert_eq!(store.take(104, 3, &[1, 2, 3, 4], &mut pcm), None);
        assert_eq!(store.take(104, 4, &[1, 2, 3, 5], &mut pcm), None);
        // Room too small for the samples: nothing.
        assert_eq!(store.take(104, 4, &[1, 2, 3, 4], &mut pcm[..4]), None);
    }
}
