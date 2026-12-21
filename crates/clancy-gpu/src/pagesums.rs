//! Which pages of a buffer object changed since its bytes last went up to the card
//! (`CLANCY_BUFOBJ_PAGES`, `crate::shadow` `object_pages_up`).
//!
//! The title closes write locks on buffer objects of a megabyte or two every frame and writes
//! little of them, and each close sent the whole object up again. [`Last`] keeps a sum of each
//! page of [`PAGE`] bytes the card's copy has; at the next close title memory is read once, a
//! [`STEP`] at a time into memory of ours, and only the pages with another sum go up. What went up
//! is what the sum was made from: a page the title writes while it is read is caught by the
//! close of that write, as before.
//!
//! **The card keeps the right bytes only if nothing else writes the copy.** That is so for a
//! buffer object in its class (`crate::bufobj`): the CPU writes it and the card reads it, and an
//! object shaders or copies write leaves the class, whose copies go up whole or are others. The one
//! write that does not take it out, a program's that stores by address (`crate::memory`), is
//! declared before it runs, and from then on the object goes up whole
//! (`bufobj::Object::only_uploads_write`). It is not so for taken buffers or the fed heap, which
//! shaders write.
//!
//! **The sum** ([`Sum`]) is a universal hash and not a checksum of a fixed kind: with the page as
//! words `m` of 8 bytes and a key `k` of as many, drawn at random when the process starts, the
//! carry-less products `(m[2i] ^ k[2i]) * (m[2i + 1] ^ k[2i + 1])` xored together. Take two
//! different pages and a word in which they differ: the difference of their sums is that word's
//! difference times the key word beside it, xored with what does not depend on that key word. The
//! product by a value that is not 0 is another one for every key word, so at most one key word of
//! the 2^64 makes the two sums equal. That holds for *any* two pages, with no assumption on what
//! the title writes (which cannot depend on the key). Two sums with two keys are kept: a changed
//! page is missed with a probability of at most 2^-128. At 6,000 changed pages a frame and 60
//! frames a second one would be missed in 10^25 years.

use std::sync::OnceLock;

/// Bytes a sum is made of.
pub(crate) const PAGE: usize = 4096;
/// Title memory is read this much at a time: it stays in the processor's first caches.
const STEP: usize = 4 * PAGE;
/// Bytes of changed pages a thread keeps room for between two uploads.
const KEEP_ROOM: usize = 4 << 20;

/// A page's two sums.
type Sum = [u128; 2];

/// The words the pages' are xored with: two sums' worth.
#[repr(align(64))]
struct Key([[u8; PAGE]; 2]);

/// The key, drawn at the first use; `None` where the processor has no carry-less product (every
/// upload is then whole).
fn key() -> Option<&'static Key> {
    static KEY: OnceLock<Option<Box<Key>>> = OnceLock::new();
    KEY.get_or_init(|| {
        if !supported() {
            tracing::info!("buffer objects: this processor has no PCLMULQDQ, each upload is of the whole object");
            return None;
        }
        // The system's randomness, by the seeds the standard library draws for its hash maps,
        // drawn out with BLAKE3.
        use std::hash::{BuildHasher, Hasher};
        let mut seed = blake3::Hasher::new();
        for _ in 0..8 {
            seed.update(&std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes());
        }
        let mut key = Box::new(Key([[0; PAGE]; 2]));
        let mut out = seed.finalize_xof();
        key.0.iter_mut().for_each(|k| out.fill(k));
        Some(key)
    })
    .as_deref()
}

fn supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("pclmulqdq") && std::arch::is_x86_feature_detected!("sse2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// The sums of `page` ([`PAGE`] bytes or, the last of an object, fewer: zeros stand for the rest
/// of its last 16, and its length is the same at every look).
fn sum(key: &Key, page: &[u8]) -> Sum {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: a key is made only where the processor has the instructions ([`key`]).
        unsafe { sum_x86(key, page) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (key, page);
        unreachable!("no key is made here")
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq,sse2")]
fn sum_x86(key: &Key, page: &[u8]) -> Sum {
    use std::arch::x86_64::{__m128i, _mm_clmulepi64_si128, _mm_loadu_si128, _mm_setzero_si128, _mm_storeu_si128, _mm_xor_si128};
    /// Blocks of 16 bytes taken side by side.
    const WIDE: usize = 4;
    assert!(page.len() <= PAGE);
    let load = |at: &[u8; 16]| {
        // SAFETY: 16 readable bytes, any alignment.
        unsafe { _mm_loadu_si128(at.as_ptr().cast::<__m128i>()) }
    };
    let mut sums = [[_mm_setzero_si128(); WIDE]; 2];
    let (blocks, rest) = page.as_chunks::<16>();
    let keys = [key.0[0].as_chunks::<16>().0, key.0[1].as_chunks::<16>().0];
    let (wide, few) = blocks.as_chunks::<WIDE>();
    for (i, four) in wide.iter().enumerate() {
        let k = [&keys[0][i * WIDE..][..WIDE], &keys[1][i * WIDE..][..WIDE]];
        for lane in 0..WIDE {
            let m = load(&four[lane]);
            for s in 0..2 {
                let x = _mm_xor_si128(m, load(&k[s][lane]));
                sums[s][lane] = _mm_xor_si128(sums[s][lane], _mm_clmulepi64_si128::<0x10>(x, x));
            }
        }
    }
    let mut tail = [0u8; 16];
    tail[..rest.len()].copy_from_slice(rest);
    let first = wide.len() * WIDE;
    for (i, block) in few.iter().chain((!rest.is_empty()).then_some(&tail)).enumerate() {
        let m = load(block);
        for s in 0..2 {
            let x = _mm_xor_si128(m, load(&keys[s][first + i]));
            sums[s][0] = _mm_xor_si128(sums[s][0], _mm_clmulepi64_si128::<0x10>(x, x));
        }
    }
    sums.map(|lanes| {
        let all = lanes.into_iter().fold(_mm_setzero_si128(), |a, b| _mm_xor_si128(a, b));
        let mut out = [0u8; 16];
        // SAFETY: 16 writable bytes, any alignment.
        unsafe { _mm_storeu_si128(out.as_mut_ptr().cast::<__m128i>(), all) };
        u128::from_le_bytes(out)
    })
}

/// The sums of the pages an object's copy on the card has, from its first close on; none before,
/// and none once [`Last::forget`] was called.
#[derive(Default)]
pub(crate) struct Last {
    sums: Vec<Sum>,
}

impl Last {
    /// Whether a look has been taken since the last [`Last::forget`].
    pub(crate) fn known(&self) -> bool {
        !self.sums.is_empty()
    }

    /// What the card has is not known any more: the next look finds every page changed.
    pub(crate) fn forget(&mut self) {
        self.sums = Vec::new();
    }

    /// Reads an object of `len` bytes with `read` (the bytes from an offset on, in order), gives
    /// `changed` each page that is not as the last look left it (its offset and bytes, in
    /// order), and keeps the pages' sums. The caller puts what it is given on the card, or calls
    /// [`Last::forget`]. False, with nothing read, where pages have no sums on this processor.
    pub(crate) fn look(
        &mut self,
        len: usize,
        mut read: impl FnMut(usize, &mut [u8]),
        mut changed: impl FnMut(usize, &[u8]),
    ) -> bool {
        let Some(key) = key() else { return false };
        // (Out of `self` until every page has been looked at: were a call here to panic, nothing
        // would be known.)
        let mut sums = std::mem::take(&mut self.sums);
        let pages = len.div_ceil(PAGE);
        if sums.len() != pages {
            sums = Vec::with_capacity(pages);
        }
        let known = !sums.is_empty();
        #[repr(align(64))]
        struct Step([u8; STEP]);
        let mut step = Step([0; STEP]);
        for from in (0..len).step_by(STEP) {
            let bytes = &mut step.0[..STEP.min(len - from)];
            read(from, bytes);
            for (i, page) in bytes.chunks(PAGE).enumerate() {
                let (at, now) = (from + i * PAGE, sum(key, page));
                if !known {
                    sums.push(now);
                } else if std::mem::replace(&mut sums[at / PAGE], now) == now {
                    continue;
                }
                changed(at, page);
            }
        }
        self.sums = sums;
        true
    }
}

/// Changed pages gathered one behind the other, for one piece of upload memory.
#[derive(Default)]
pub(crate) struct Gathered {
    pub(crate) bytes: Vec<u8>,
    /// Runs of pages: where each begins in the object, and its bytes. They lie one behind the
    /// other in `bytes`.
    pub(crate) runs: Vec<(u64, u64)>,
}

impl Gathered {
    pub(crate) fn add(&mut self, at: usize, page: &[u8]) {
        self.bytes.extend_from_slice(page);
        match self.runs.last_mut() {
            Some((from, len)) if *from + *len == at as u64 => *len += page.len() as u64,
            _ => self.runs.push((at as u64, page.len() as u64)),
        }
    }

    /// Empty again, with its room if that is not much.
    pub(crate) fn clear(&mut self) {
        self.bytes.clear();
        self.runs.clear();
        if self.bytes.capacity() > KEEP_ROOM {
            self.bytes = Vec::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Random(u64);
    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// The object `title` goes to `card` as an upload takes it; the runs that did.
    fn up(last: &mut Last, title: &[u8], card: &mut [u8]) -> Vec<(u64, u64)> {
        let mut gathered = Gathered::default();
        assert!(last.look(title.len(), |at, to| to.copy_from_slice(&title[at..at + to.len()]), |at, page| gathered.add(at, page)));
        let mut from = 0;
        for &(at, len) in &gathered.runs {
            card[at as usize..(at + len) as usize].copy_from_slice(&gathered.bytes[from..from + len as usize]);
            from += len as usize;
        }
        assert_eq!(from, gathered.bytes.len());
        gathered.runs
    }

    /// The sum by its definition, bit by bit.
    fn slow(key: &[u8; PAGE], page: &[u8]) -> u128 {
        let mut padded = page.to_vec();
        padded.resize(page.len().next_multiple_of(16), 0);
        let word = |of: &[u8], at: usize| u64::from_le_bytes(of[at..at + 8].try_into().unwrap());
        (0..padded.len()).step_by(16).fold(0, |all, at| {
            let (a, b) = (word(&padded, at) ^ word(key, at), word(&padded, at + 8) ^ word(key, at + 8));
            (0..64).filter(|bit| b >> bit & 1 != 0).fold(all, |all, bit| all ^ u128::from(a) << bit)
        })
    }

    #[test]
    fn the_sum_is_its_definition() {
        let Some(key) = key() else { return };
        let mut random = Random(5);
        for len in [1, 7, 8, 16, 17, 63, 64, 65, 100, 1024, 4000, 4095, PAGE] {
            let page: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
            assert_eq!(sum(key, &page), [slow(&key.0[0], &page), slow(&key.0[1], &page)], "{len} bytes");
        }
        assert_ne!(key.0[0], key.0[1]);
        assert!(key.0.iter().flatten().any(|&b| b != 0));
    }

    #[test]
    fn every_change_of_one_bit_and_of_one_word_changes_both_sums() {
        let Some(key) = key() else { return };
        let mut random = Random(77);
        let mut page: Vec<u8> = (0..PAGE).map(|_| random.next() as u8).collect();
        let was = sum(key, &page);
        let differ = |now: Sum| now[0] != was[0] && now[1] != was[1];
        for bit in 0..8 * PAGE {
            page[bit / 8] ^= 1 << (bit % 8);
            assert!(differ(sum(key, &page)), "bit {bit}");
            page[bit / 8] ^= 1 << (bit % 8);
        }
        for word in (0..PAGE).step_by(8) {
            let old: [u8; 8] = page[word..word + 8].try_into().unwrap();
            page[word..word + 8].copy_from_slice(&random.next().to_le_bytes());
            assert!(differ(sum(key, &page)), "word {word}");
            page[word..word + 8].copy_from_slice(&old);
        }
        // Words that change places, which a plain xor or sum of them would not see.
        for _ in 0..10_000 {
            let (a, b) = (random.below(PAGE / 16) * 16, random.below(PAGE / 16) * 16);
            if page[a..a + 16] == page[b..b + 16] {
                continue;
            }
            for i in 0..16 {
                page.swap(a + i, b + i);
            }
            assert!(differ(sum(key, &page)), "{a} and {b}");
            for i in 0..16 {
                page.swap(a + i, b + i);
            }
        }
        assert_eq!(sum(key, &page), was);
    }

    #[test]
    fn the_card_has_the_titles_bytes_after_every_upload() {
        if key().is_none() {
            return;
        }
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let mut left_out = 0;
        for len in [1, 100, PAGE - 1, PAGE, PAGE + 1, STEP - 1, STEP, STEP + PAGE + 7, 5 * STEP + 33] {
            let (mut title, mut card, mut last) = (vec![7u8; len], vec![0u8; len], Last::default());
            for round in 0..300 {
                for _ in 0..random.below(4) {
                    let at = random.below(len);
                    let n = 1 + random.below((len - at).min(9000));
                    let byte = random.next() as u8;
                    title[at..at + n].fill(byte);
                }
                if random.below(30) == 0 {
                    // Another hand wrote the copy, and said so.
                    last.forget();
                    card.fill(random.next() as u8);
                }
                let runs = up(&mut last, &title, &mut card);
                left_out += len - runs.iter().map(|r| r.1 as usize).sum::<usize>();
                assert!(card == title, "{len} bytes, round {round}");
            }
        }
        assert!(left_out > 1 << 20, "pages were left out: {left_out} bytes");
    }

    #[test]
    fn one_changed_byte_takes_its_page_up_and_no_other() {
        if key().is_none() {
            return;
        }
        let len = 3 * STEP + PAGE + 100;
        let (mut title, mut card, mut last) = (vec![1u8; len], vec![0u8; len], Last::default());
        assert_eq!(up(&mut last, &title, &mut card), [(0, len as u64)]);
        assert_eq!(up(&mut last, &title, &mut card), []);
        for at in [0, PAGE - 1, PAGE, 2 * STEP + 5, len - 1] {
            title[at] ^= 0x80;
            let page = at / PAGE * PAGE;
            assert_eq!(up(&mut last, &title, &mut card), [(page as u64, (len - page).min(PAGE) as u64)], "byte {at}");
        }
        // Neighbours are one run, also over a step's end.
        for at in [STEP - 1, STEP, STEP + PAGE] {
            title[at] = 9;
        }
        assert_eq!(up(&mut last, &title, &mut card), [((STEP - PAGE) as u64, 3 * PAGE as u64)]);
        last.forget();
        assert_eq!(up(&mut last, &title, &mut card), [(0, len as u64)]);
        assert!(card == title);
    }

    /// What a look costs against a plain copy (`cargo test --release -p clancy-gpu pagesums -- --ignored --nocapture`).
    #[test]
    #[ignore = "a measurement"]
    fn what_a_look_costs() {
        let len = 2 << 20;
        let mut random = Random(3);
        let many: Vec<Vec<u8>> = (0..16).map(|_| (0..len).map(|_| random.next() as u8).collect()).collect();
        let mut lasts: Vec<Last> = many.iter().map(|_| Last::default()).collect();
        let mut into = vec![0u8; len];
        let rounds = 40;
        let mut gathered = 0;
        let mut look = |lasts: &mut Vec<Last>| {
            let since = std::time::Instant::now();
            for _ in 0..rounds {
                for (title, last) in many.iter().zip(lasts.iter_mut()) {
                    last.look(len, |at, to| to.copy_from_slice(&title[at..at + to.len()]), |_, page| gathered += page.len());
                }
            }
            since.elapsed().as_secs_f64()
        };
        look(&mut lasts);
        let looked = look(&mut lasts);
        let since = std::time::Instant::now();
        for _ in 0..rounds {
            for title in &many {
                into.copy_from_slice(title);
                std::hint::black_box(&mut into);
            }
        }
        let copied = since.elapsed().as_secs_f64();
        let gb = (rounds * many.len() * len) as f64 / 1e9;
        println!("look {:.1} GB/s, plain copy {:.1} GB/s ({gathered} bytes gathered)", gb / looked, gb / copied);
    }
}
