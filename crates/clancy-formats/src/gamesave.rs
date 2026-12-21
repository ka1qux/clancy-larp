//! The title's story saves, as its game save containers hold them (build
//! 1.0.2.1; the PlayStation 5 build writes the same data). Pure: bytes in,
//! bytes out.
//!
//! A story save container has two blobs. The data (`Save Game Data`, blob
//! `0`) is an `ASAV` header of [`HEADER`] bytes and the save itself: a
//! `JSAV` document (a header, an index of hashed blocks and the JSON text
//! they point into) packed as one LZ4 block. When the header's flags have
//! [`SIGNED`] and [`ENCRYPTED`] the packed block is padded to 16 bytes and
//! encrypted, with 32 bytes more after it; the header stays plain. The
//! header blob (`Save Game Header`, blob `1`, [`HEADER_BLOB`] bytes) repeats
//! what the load menu shows (name, time, mission, sizes) with two hashes.
//!
//! Every checksum is a one-at-a-time hash over signed bytes ([`checksum`]):
//! the `ASAV` header's over itself with its checksum field zeroed (seed
//! [`HEADER_SEED`]), the header blob's over the whole data blob and over its
//! own fields in a fixed order. The title builds the header with the save's
//! mission, completion and slot number and an autosave byte; it checks the
//! flags when it reads a save, and decrypts only one that has them.

/// Bytes of the `ASAV` header.
pub const HEADER: usize = 0x170;
/// Bytes of the header blob.
pub const HEADER_BLOB: usize = 0x128;
/// Seed of the `ASAV` header's checksum.
pub const HEADER_SEED: u32 = 0x4bf6_72ed;
/// The header's version on the Xbox Series build; the PlayStation 5 build
/// writes 1.
pub const XBOX: u32 = 2;
/// The header's kind of a story save (other kinds are the profile's).
pub const STORY: u32 = 1;
/// Flag: the packed block carries a signature.
pub const SIGNED: u32 = 0x80;
/// Flag: the packed block is encrypted.
pub const ENCRYPTED: u32 = 0x100;
/// The most a data blob may be: what one save update may write.
pub const MAX_DATA: usize = 16 << 20;
/// The most an unpacked `JSAV` may be.
pub const MAX_JSAV: usize = 64 << 20;

/// Offsets in the `ASAV` header (u32 LE unless said).
pub mod at {
    pub const VERSION: usize = 0x04;
    pub const KIND: usize = 0x08;
    /// 3 in every save seen, both consoles.
    pub const FORMAT: usize = 0x0C;
    pub const FLAGS: usize = 0x10;
    /// The header's own length, [`super::HEADER`].
    pub const HEADER_LEN: usize = 0x14;
    /// Header and packed block, before any padding.
    pub const PACKED: usize = 0x18;
    /// Header and unpacked `JSAV`.
    pub const UNPACKED: usize = 0x1C;
    /// Seconds since 1970 (8 bytes, the high four zero).
    pub const TIME: usize = 0x20;
    /// The name the load menu shows, UTF-16 LE, [`NAME_LEN`] bytes.
    pub const NAME: usize = 0x28;
    pub const NAME_LEN: usize = 0x100;
    /// The container's name, ASCII, [`CONTAINER_LEN`] bytes.
    pub const CONTAINER: usize = 0x128;
    pub const CONTAINER_LEN: usize = 0x28;
    /// A byte, 1 in the autosave's slot.
    pub const AUTOSAVE: usize = 0x152;
    pub const MISSION: usize = 0x154;
    /// f32, percent.
    pub const COMPLETION: usize = 0x158;
    /// The slot's number (`SARC0015` has 15).
    pub const SLOT: usize = 0x15C;
    pub const CHECKSUM: usize = 0x160;
    /// The whole data blob's length.
    pub const LENGTH: usize = 0x168;
}

/// The one-at-a-time hash over signed bytes, from `seed`, finished. A
/// chained hash passes the previous result as the seed.
pub fn checksum(bytes: &[u8], seed: u32) -> u32 {
    let mut h = seed;
    for &b in bytes {
        h = h.wrapping_add(b as i8 as i32 as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// The LZ4 block format (no frame): sequences of literals and matches
/// within the last 64 KiB.
pub mod lz4 {
    /// `src` unpacked to exactly `len` bytes; `None` for a block that does
    /// not decode to that length.
    pub fn decompress(src: &[u8], len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        let mut i = 0usize;
        let length = |i: &mut usize, mut n: usize| -> Option<usize> {
            if n == 15 {
                loop {
                    let b = *src.get(*i)?;
                    *i += 1;
                    n = n.checked_add(usize::from(b))?;
                    if b != 255 {
                        break;
                    }
                }
            }
            Some(n)
        };
        loop {
            let token = *src.get(i)?;
            i += 1;
            let literals = length(&mut i, usize::from(token >> 4))?;
            let bytes = src.get(i..i.checked_add(literals)?)?;
            if out.len() + literals > len {
                return None;
            }
            out.extend_from_slice(bytes);
            i += literals;
            if i == src.len() {
                break;
            }
            let offset = usize::from(u16::from_le_bytes([*src.get(i)?, *src.get(i + 1)?]));
            i += 2;
            if offset == 0 || offset > out.len() {
                return None;
            }
            let matched = length(&mut i, usize::from(token & 15))?.checked_add(4)?;
            if out.len() + matched > len {
                return None;
            }
            let from = out.len() - offset;
            for k in 0..matched {
                out.push(out[from + k]);
            }
        }
        (out.len() == len).then_some(out)
    }

    /// The format's end rules: the last match starts at least 12 bytes
    /// before the end, and the last 5 bytes are literals.
    const MATCH_START_LIMIT: usize = 12;
    const LAST_LITERALS: usize = 5;

    fn put_length(out: &mut Vec<u8>, mut n: usize) {
        while n >= 255 {
            out.push(255);
            n -= 255;
        }
        out.push(n as u8);
    }

    fn sequence(out: &mut Vec<u8>, literals: &[u8], matched: Option<(usize, usize)>) {
        let lit = literals.len();
        let ml = matched.map_or(0, |(_, len)| len - 4);
        out.push(((lit.min(15) as u8) << 4) | ml.min(15) as u8);
        if lit >= 15 {
            put_length(out, lit - 15);
        }
        out.extend_from_slice(literals);
        if let Some((offset, _)) = matched {
            out.extend_from_slice(&(offset as u16).to_le_bytes());
            if ml >= 15 {
                put_length(out, ml - 15);
            }
        }
    }

    fn word(src: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([src[at], src[at + 1], src[at + 2], src[at + 3]])
    }

    /// `src` packed as one block (greedy, one candidate per hash).
    pub fn compress(src: &[u8]) -> Vec<u8> {
        let n = src.len();
        let mut out = Vec::with_capacity(n + n / 255 + 16);
        let mut anchor = 0;
        if n > MATCH_START_LIMIT {
            const BITS: u32 = 16;
            let mut table = vec![u32::MAX; 1 << BITS];
            let hash = |v: u32| (v.wrapping_mul(2_654_435_761) >> (32 - BITS)) as usize;
            let last_start = n - MATCH_START_LIMIT;
            let match_end = n - LAST_LITERALS;
            let mut p = 0;
            while p < last_start {
                let v = word(src, p);
                let h = hash(v);
                let candidate = table[h] as usize;
                table[h] = p as u32;
                if candidate < p && p - candidate <= 65_535 && word(src, candidate) == v {
                    let mut len = 4;
                    while p + len < match_end && src[candidate + len] == src[p + len] {
                        len += 1;
                    }
                    sequence(&mut out, &src[anchor..p], Some((p - candidate, len)));
                    p += len;
                    anchor = p;
                } else {
                    p += 1;
                }
            }
        }
        sequence(&mut out, &src[anchor..], None);
        out
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// What a file holds, by its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An unpacked, decrypted `JSAV` (what PlayStation 5 save tools give).
    Jsav,
    /// An `ASAV` data blob: its header's version, kind and flags.
    Asav { version: u32, kind: u32, flags: u32 },
    /// A save sealed by another layer (`SLAY`), not readable here.
    Sealed,
    Other,
}

impl Kind {
    /// An `ASAV` whose block is encrypted.
    pub fn encrypted(self) -> bool {
        matches!(self, Kind::Asav { flags, .. } if flags & (SIGNED | ENCRYPTED) != 0) || self == Kind::Sealed
    }
}

/// What `file` holds.
pub fn kind(file: &[u8]) -> Kind {
    match file.get(..4) {
        Some(b"JSAV") => Kind::Jsav,
        Some(b"SLAY") => Kind::Sealed,
        Some(b"ASAV") if file.len() >= HEADER => Kind::Asav {
            version: u32_at(file, at::VERSION),
            kind: u32_at(file, at::KIND),
            flags: u32_at(file, at::FLAGS),
        },
        _ => Kind::Other,
    }
}

/// Why a save cannot be taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a story save (another kind of `ASAV`, or not a save).
    NotStory,
    /// Encrypted by a build whose keys these are not (the PlayStation 5's).
    Encrypted,
    /// Past [`MAX_DATA`] or [`MAX_JSAV`].
    TooLarge,
    /// Its own checks fail: the reason.
    Corrupt(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotStory => f.write_str("not a story save"),
            Error::Encrypted => f.write_str("encrypted by another console's build"),
            Error::TooLarge => f.write_str("larger than a save may be"),
            Error::Corrupt(why) => write!(f, "damaged: {why}"),
        }
    }
}

/// The checks a `JSAV` passes: its magic, and an index of blocks that all
/// lie inside it.
pub fn jsav_ok(jsav: &[u8]) -> Result<(), Error> {
    if jsav.len() > MAX_JSAV {
        return Err(Error::TooLarge);
    }
    if jsav.get(..4) != Some(b"JSAV") || jsav.len() < 16 {
        return Err(Error::Corrupt("no JSAV header"));
    }
    let blocks = u64::from(u32_at(jsav, 8)) + u64::from(u32_at(jsav, 12));
    let index_end = 16 + blocks * 20;
    if blocks == 0 || index_end > jsav.len() as u64 {
        return Err(Error::Corrupt("JSAV index out of bounds"));
    }
    for i in 0..blocks as usize {
        let entry = 16 + i * 20;
        let (offset, size) = (u64::from(u32_at(jsav, entry + 12)), u64::from(u32_at(jsav, entry + 16)));
        if offset < index_end || offset + size > jsav.len() as u64 {
            return Err(Error::Corrupt("JSAV block out of bounds"));
        }
    }
    Ok(())
}

/// What the load menu shows of a save, taken from an `ASAV` header (either
/// console's): the name, mission and completion.
#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    /// UTF-16 LE, NUL padded.
    pub name: [u8; at::NAME_LEN],
    pub mission: u32,
    pub completion: f32,
}

impl Details {
    /// `name` with no mission or completion known.
    pub fn named(name: &str) -> Details {
        let mut out = [0u8; at::NAME_LEN];
        let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let n = units.len().min(at::NAME_LEN - 2) & !1;
        out[..n].copy_from_slice(&units[..n]);
        Details { name: out, mission: 0, completion: 0.0 }
    }

    /// The details of the `ASAV` header at the start of `header`.
    pub fn of(header: &[u8]) -> Option<Details> {
        if header.len() < HEADER || &header[..4] != b"ASAV" {
            return None;
        }
        let mut name = [0u8; at::NAME_LEN];
        name.copy_from_slice(&header[at::NAME..at::NAME + at::NAME_LEN]);
        let completion = f32::from_bits(u32_at(header, at::COMPLETION));
        Some(Details {
            name,
            mission: u32_at(header, at::MISSION),
            completion: if completion.is_finite() && (0.0..=100.0).contains(&completion) { completion } else { 0.0 },
        })
    }

    /// The name as text, up to its first NUL.
    pub fn text(&self) -> String {
        let units: Vec<u16> = self.name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        String::from_utf16_lossy(&units)
    }
}

/// Where a save goes: its container's name (`SARC0003`), the slot's number
/// and the time it is dated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub container: String,
    pub slot: u32,
    pub time: u32,
}

/// `header` placed: container name, slot, time, not an autosave, its length
/// and checksum.
fn place(header: &mut [u8], placement: &Placement, length: usize) {
    header[at::CONTAINER..at::CONTAINER + at::CONTAINER_LEN].fill(0);
    let name = placement.container.as_bytes();
    let n = name.len().min(at::CONTAINER_LEN - 1);
    header[at::CONTAINER..at::CONTAINER + n].copy_from_slice(&name[..n]);
    header[at::TIME..at::TIME + 8].copy_from_slice(&u64::from(placement.time).to_le_bytes());
    header[at::AUTOSAVE] = 0;
    put_u32(header, at::SLOT, placement.slot);
    put_u32(header, at::LENGTH, length as u32);
    put_u32(header, at::CHECKSUM, header_checksum(header));
}

/// The checksum of an `ASAV` header (its checksum field taken as zero).
pub fn header_checksum(header: &[u8]) -> u32 {
    let mut copy = [0u8; HEADER];
    copy.copy_from_slice(&header[..HEADER]);
    copy[at::CHECKSUM..at::CHECKSUM + 4].fill(0);
    checksum(&copy, HEADER_SEED)
}

/// A plain data blob of the Xbox build for `jsav`, with `details`, placed.
pub fn plain(jsav: &[u8], details: &Details, placement: &Placement) -> Result<Vec<u8>, Error> {
    jsav_ok(jsav)?;
    let packed = lz4::compress(jsav);
    let length = HEADER + packed.len();
    if length > MAX_DATA {
        return Err(Error::TooLarge);
    }
    let mut out = vec![0u8; HEADER];
    out[..4].copy_from_slice(b"ASAV");
    put_u32(&mut out, at::VERSION, XBOX);
    put_u32(&mut out, at::KIND, STORY);
    put_u32(&mut out, at::FORMAT, 3);
    put_u32(&mut out, at::HEADER_LEN, HEADER as u32);
    put_u32(&mut out, at::PACKED, length as u32);
    put_u32(&mut out, at::UNPACKED, (HEADER + jsav.len()) as u32);
    out[at::NAME..at::NAME + at::NAME_LEN].copy_from_slice(&details.name);
    put_u32(&mut out, at::MISSION, details.mission);
    put_u32(&mut out, at::COMPLETION, details.completion.to_bits());
    place(&mut out, placement, length);
    out.extend_from_slice(&packed);
    // What was built reads back as the same save.
    if unpack(&out)? != jsav {
        return Err(Error::Corrupt("packed block does not read back"));
    }
    Ok(out)
}

/// The `JSAV` of a plain data blob (either console's), its checks passed.
pub fn unpack(data: &[u8]) -> Result<Vec<u8>, Error> {
    let header = header_of(data)?;
    if header.flags & (SIGNED | ENCRYPTED) != 0 {
        return Err(Error::Encrypted);
    }
    if header.packed != data.len() {
        return Err(Error::Corrupt("packed size is not the blob's"));
    }
    let len = header.unpacked.checked_sub(HEADER).ok_or(Error::Corrupt("unpacked size below the header"))?;
    if len > MAX_JSAV {
        return Err(Error::TooLarge);
    }
    let jsav = lz4::decompress(&data[HEADER..], len).ok_or(Error::Corrupt("packed block does not unpack"))?;
    jsav_ok(&jsav)?;
    Ok(jsav)
}

struct Fields {
    version: u32,
    flags: u32,
    packed: usize,
    unpacked: usize,
}

/// The checked fields of a story save's `ASAV` header.
fn header_of(data: &[u8]) -> Result<Fields, Error> {
    let Kind::Asav { version, kind: what, flags } = kind(data) else {
        return Err(Error::NotStory);
    };
    if what != STORY {
        return Err(Error::NotStory);
    }
    if u32_at(data, at::HEADER_LEN) as usize != HEADER {
        return Err(Error::Corrupt("header length"));
    }
    if data.len() > MAX_DATA {
        return Err(Error::TooLarge);
    }
    if version == XBOX && header_checksum(data) != u32_at(data, at::CHECKSUM) {
        return Err(Error::Corrupt("header checksum"));
    }
    let packed = u32_at(data, at::PACKED) as usize;
    if packed < HEADER || packed > data.len() {
        return Err(Error::Corrupt("packed size"));
    }
    Ok(Fields { version, flags, packed, unpacked: u32_at(data, at::UNPACKED) as usize })
}

/// A story save's data blob from either console, placed: an Xbox one keeps
/// its block as it is (encrypted or not: the title's keys are its own, the
/// same on every console) and takes the new header fields; a plain one of
/// the PlayStation 5 is unpacked and packed again as the Xbox's. An
/// encrypted PlayStation 5 one is refused.
pub fn placed(data: &[u8], placement: &Placement) -> Result<Vec<u8>, Error> {
    let header = header_of(data)?;
    if header.version != XBOX {
        if header.flags & (SIGNED | ENCRYPTED) != 0 {
            return Err(Error::Encrypted);
        }
        let details = Details::of(data).ok_or(Error::NotStory)?;
        return plain(&unpack(data)?, &details, placement);
    }
    if header.flags & (SIGNED | ENCRYPTED) == 0 {
        unpack(data)?;
    } else {
        sealed_ok(data, &header)?;
    }
    let mut out = data.to_vec();
    place(&mut out, placement, data.len());
    Ok(out)
}

/// The bytes after an encrypted save's header for a packed block of `packed` bytes: the
/// padding, then 32 bytes. The title's padding routine (+0x4C117E0, build 1.0.2.1) always
/// adds `16 - (packed & 15)` bytes, each of that value: 1 to 16, a whole block when `packed`
/// is a multiple of 16 (its reader, +0x4C11810, takes 16 as well).
pub fn sealed_len(packed: usize) -> usize {
    (packed & !15) + 16 + 32
}

/// The checks an encrypted Xbox data blob passes without its key: both flags, the format,
/// sizes that fit the title's limits, its length field, and a length that is the packed
/// block's padded and followed by its 32 bytes (the header's checksum is checked before).
fn sealed_ok(data: &[u8], header: &Fields) -> Result<(), Error> {
    if header.flags & (SIGNED | ENCRYPTED) != SIGNED | ENCRYPTED {
        return Err(Error::Corrupt("encrypted flags"));
    }
    if u32_at(data, at::FORMAT) != 3 {
        return Err(Error::Corrupt("header format"));
    }
    let unpacked = header.unpacked.checked_sub(HEADER).ok_or(Error::Corrupt("unpacked size below the header"))?;
    if unpacked < 16 {
        return Err(Error::Corrupt("unpacked size below a JSAV"));
    }
    if unpacked > MAX_JSAV {
        return Err(Error::TooLarge);
    }
    if header.packed <= HEADER {
        return Err(Error::Corrupt("packed size"));
    }
    if u32_at(data, at::LENGTH) as usize != data.len() || data.len() != HEADER + sealed_len(header.packed - HEADER) {
        return Err(Error::Corrupt("encrypted length"));
    }
    Ok(())
}

/// The header blob for a data blob, as the title writes it.
pub fn header_blob(data: &[u8]) -> [u8; HEADER_BLOB] {
    let mut out = [0u8; HEADER_BLOB];
    put_u32(&mut out, 0, 6);
    put_u32(&mut out, 4, data.len() as u32);
    put_u32(&mut out, 8, checksum(data, 0));
    out[0x10..0x18].copy_from_slice(&data[at::TIME..at::TIME + 8]);
    out[0x18..0x1C].copy_from_slice(&data[at::MISSION..at::MISSION + 4]);
    out[0x1C..0x20].copy_from_slice(&data[at::PACKED..at::PACKED + 4]);
    out[0x20..0x24].copy_from_slice(&data[at::UNPACKED..at::UNPACKED + 4]);
    out[0x24..0x124].copy_from_slice(&data[at::NAME..at::NAME + at::NAME_LEN]);
    let hash = header_blob_checksum(&out);
    put_u32(&mut out, 0xC, hash);
    out
}

/// The header blob's own hash: its fields chained in the title's order.
fn header_blob_checksum(blob: &[u8]) -> u32 {
    [0x10..0x18, 0x24..0x124, 0x18..0x1C, 0x1C..0x20, 0x20..0x24, 0x08..0x0C]
        .into_iter()
        .fold(0, |h, r| checksum(&blob[r], h))
}

/// Whether a data blob and its header blob agree, all checksums included.
pub fn check(data: &[u8], blob: &[u8]) -> Result<(), Error> {
    header_of(data)?;
    if blob.len() != HEADER_BLOB || blob[..] != header_blob(data)[..] {
        return Err(Error::Corrupt("header blob"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small `JSAV` of `blocks` JSON blocks, its index pointing into its text.
    pub(crate) fn synthetic_jsav(blocks: usize) -> Vec<u8> {
        let mut text = String::from("{\"CodeSaveBlocks\":[\r\n");
        let mut spans = Vec::new();
        let start = 16 + blocks * 20 + 4;
        for i in 0..blocks {
            if i > 0 {
                text.push_str(",\r\n");
            }
            let block = format!("{{\"id\":{i},\"cash\":{},\"name\":\"block {i} {}\"}}", i * 1000, "x".repeat(i % 7));
            spans.push((start + text.len(), block.len()));
            text.push_str(&block);
        }
        text.push_str("]\r\n}");
        let mut out = Vec::new();
        out.extend_from_slice(b"JSAV");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(blocks as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (i, (offset, size)) in spans.iter().enumerate() {
            for v in [0x1000_0000 + i as u32, 1, 0, *offset as u32, *size as u32] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(&[0; 9]);
        out
    }

    fn placement(slot: u32) -> Placement {
        Placement { container: format!("SARC{slot:04}"), slot, time: 0x6B20_B9BA }
    }

    /// The one-at-a-time hash takes bytes as signed and chains through seeds.
    #[test]
    fn the_checksum_takes_bytes_as_signed() {
        assert_eq!(checksum(&[], 0), 0);
        // Worked by hand: one byte 0x01 from 0 is 0x0402 after mixing.
        let one = { let h: u32 = 1; let h = h.wrapping_add(h << 10); h ^ (h >> 6) };
        let fin = |h: u32| { let h = h.wrapping_add(h << 3); let h = h ^ (h >> 11); h.wrapping_add(h << 15) };
        assert_eq!(checksum(&[1], 0), fin(one));
        // 0xFF counts as -1, not 255.
        let minus = { let h = 0u32.wrapping_sub(1); let h = h.wrapping_add(h << 10); h ^ (h >> 6) };
        assert_eq!(checksum(&[0xFF], 0), fin(minus));
        assert_ne!(checksum(&[0xFF], 0), checksum(&[0x7F], 0));
        assert_ne!(checksum(b"abc", HEADER_SEED), checksum(b"abc", 0));
    }

    /// LZ4: every kind of input comes back the same, and broken blocks are refused.
    #[test]
    fn lz4_round_trips_and_refuses_broken_blocks() {
        let mut inputs: Vec<Vec<u8>> = vec![vec![], vec![7], b"abcdefghijkl".to_vec(), b"abcdefghijklm".to_vec(), vec![0; 100_000]];
        let mut seed = 0x1234_5678u32;
        let noise: Vec<u8> = (0..70_000).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect();
        inputs.push(noise.clone());
        inputs.push(noise.iter().map(|b| b % 4).collect());
        inputs.push(synthetic_jsav(300));
        inputs.push([b"x".repeat(300), noise[..1000].to_vec(), b"x".repeat(70_000)].concat());
        for input in &inputs {
            let packed = lz4::compress(input);
            assert_eq!(lz4::decompress(&packed, input.len()).as_deref(), Some(&input[..]), "len {}", input.len());
            // The end rules: the block ends in literals.
            assert_eq!(lz4::decompress(&packed, input.len() + 1), None);
        }
        assert!(lz4::compress(&vec![0; 100_000]).len() < 1000);
        // Truncated, an offset before the start, an offset of 0.
        let packed = lz4::compress(&synthetic_jsav(50));
        assert_eq!(lz4::decompress(&packed[..packed.len() - 3], synthetic_jsav(50).len()), None);
        assert_eq!(lz4::decompress(&[0x14, b'a', 9, 0], 6), None);
        assert_eq!(lz4::decompress(&[0x14, b'a', 0, 0], 6), None);
        // A match that overlaps its own output, then an empty last sequence.
        assert_eq!(lz4::decompress(&[0x14, b'a', 1, 0, 0x00], 9), Some(b"aaaaaaaaa".to_vec()));
        // A block may not end on a match.
        assert_eq!(lz4::decompress(&[0x14, b'a', 1, 0], 9), None);
        assert_eq!(lz4::decompress(&[0x14, b'a', 1, 0, 0x10, b'b'], 10), Some(b"aaaaaaaaab".to_vec()));
    }

    /// A `JSAV` becomes an Xbox data blob and a header blob whose checksums
    /// hold, and comes back unchanged.
    #[test]
    fn a_jsav_round_trips_with_its_header_and_checksums() {
        let jsav = synthetic_jsav(40);
        let details = Details { mission: 0x0A28_0800, completion: 70.29, ..Details::named("Company Cars") };
        let data = plain(&jsav, &details, &placement(3)).unwrap();
        assert_eq!(&data[..4], b"ASAV");
        assert_eq!(u32_at(&data, at::VERSION), XBOX);
        assert_eq!(u32_at(&data, at::FLAGS), 0);
        assert_eq!(u32_at(&data, at::PACKED) as usize, data.len());
        assert_eq!(u32_at(&data, at::LENGTH) as usize, data.len());
        assert_eq!(u32_at(&data, at::UNPACKED) as usize, HEADER + jsav.len());
        assert_eq!(u32_at(&data, at::SLOT), 3);
        assert_eq!(&data[at::CONTAINER..at::CONTAINER + 9], b"SARC0003\0");
        assert_eq!(header_checksum(&data), u32_at(&data, at::CHECKSUM));
        assert_eq!(Details::of(&data).unwrap().text(), "Company Cars");
        assert_eq!(unpack(&data).unwrap(), jsav);
        let blob = header_blob(&data);
        check(&data, &blob).unwrap();
        assert_eq!(u32_at(&blob, 8), checksum(&data, 0));
        assert_eq!(&blob[0x24..0x124], &data[at::NAME..at::NAME + at::NAME_LEN]);
        // A byte changed anywhere is seen.
        let mut bad = data.clone();
        bad[at::MISSION] ^= 1;
        assert_eq!(check(&bad, &blob), Err(Error::Corrupt("header checksum")));
        let mut bad = data.clone();
        *bad.last_mut().unwrap() ^= 0x55;
        assert!(check(&bad, &blob).is_err());
        let mut bad_blob = blob;
        bad_blob[0x30] ^= 1;
        assert_eq!(check(&data, &bad_blob), Err(Error::Corrupt("header blob")));
    }

    /// An Xbox save moved to another slot keeps its block and gets a new
    /// name, slot and checksum; an encrypted PlayStation 5 one is refused.
    #[test]
    fn placing_keeps_an_xbox_block_and_refuses_a_ps5_encrypted_one() {
        let jsav = synthetic_jsav(10);
        let data = plain(&jsav, &Details::named("A"), &placement(1)).unwrap();
        let moved = placed(&data, &placement(7)).unwrap();
        assert_eq!(moved[HEADER..], data[HEADER..]);
        assert_eq!(u32_at(&moved, at::SLOT), 7);
        assert_eq!(header_checksum(&moved), u32_at(&moved, at::CHECKSUM));
        assert_eq!(unpack(&moved).unwrap(), jsav);

        // Encrypted on the Xbox: kept as it is, header fields placed.
        let mut sealed = data[..HEADER].to_vec();
        sealed.extend_from_slice(&[0xA5; 64]);
        put_u32(&mut sealed, at::FLAGS, SIGNED | ENCRYPTED);
        put_u32(&mut sealed, at::PACKED, (HEADER + 20) as u32);
        assert_eq!(sealed_len(20), 64);
        let len = sealed.len() as u32;
        put_u32(&mut sealed, at::LENGTH, len);
        let sum = header_checksum(&sealed);
        put_u32(&mut sealed, at::CHECKSUM, sum);
        assert!(kind(&sealed).encrypted());
        let moved = placed(&sealed, &placement(2)).unwrap();
        assert_eq!(moved[HEADER..], sealed[HEADER..]);
        assert_eq!(unpack(&moved), Err(Error::Encrypted));
        check(&moved, &header_blob(&moved)).unwrap();

        // The same, as the PlayStation 5 writes it (version 1): refused.
        put_u32(&mut sealed, at::VERSION, 1);
        assert_eq!(placed(&sealed, &placement(2)), Err(Error::Encrypted));
        assert_eq!(kind(b"SLAY...."), Kind::Sealed);
        assert!(Kind::Sealed.encrypted());

        // A plain PlayStation 5 one is packed again as the Xbox's.
        let mut ps5 = data.clone();
        put_u32(&mut ps5, at::VERSION, 1);
        let moved = placed(&ps5, &placement(4)).unwrap();
        assert_eq!(u32_at(&moved, at::VERSION), XBOX);
        assert_eq!(unpack(&moved).unwrap(), jsav);
    }

    /// Other kinds of save and damaged ones are refused, never placed.
    #[test]
    fn other_kinds_and_damaged_saves_are_refused() {
        let jsav = synthetic_jsav(5);
        let mut data = plain(&jsav, &Details::named("A"), &placement(1)).unwrap();
        assert_eq!(kind(&jsav), Kind::Jsav);
        assert_eq!(kind(b"PK\x03\x04"), Kind::Other);
        assert_eq!(placed(b"JSAV", &placement(1)), Err(Error::NotStory));
        put_u32(&mut data, at::KIND, 8);
        assert_eq!(placed(&data, &placement(1)), Err(Error::NotStory));
        put_u32(&mut data, at::KIND, STORY);
        put_u32(&mut data, at::UNPACKED, 0x10);
        assert!(placed(&data, &placement(1)).is_err());
        let mut short = jsav.clone();
        put_u32(&mut short, 8, 1000);
        assert_eq!(jsav_ok(&short), Err(Error::Corrupt("JSAV index out of bounds")));
        assert!(plain(&short, &Details::named("A"), &placement(1)).is_err());
        let mut outside = jsav.clone();
        put_u32(&mut outside, 16 + 12, jsav.len() as u32);
        assert_eq!(jsav_ok(&outside), Err(Error::Corrupt("JSAV block out of bounds")));
    }

    fn sealed(packed: usize) -> Vec<u8> {
        let data = plain(&synthetic_jsav(3), &Details::named("S"), &placement(1)).unwrap();
        let mut out = data[..HEADER].to_vec();
        out.extend(std::iter::repeat_n(0xA5, sealed_len(packed)));
        put_u32(&mut out, at::FLAGS, SIGNED | ENCRYPTED);
        put_u32(&mut out, at::PACKED, (HEADER + packed) as u32);
        let len = out.len() as u32;
        put_u32(&mut out, at::LENGTH, len);
        let sum = header_checksum(&out);
        put_u32(&mut out, at::CHECKSUM, sum);
        out
    }

    fn resum(data: &mut [u8]) {
        let sum = header_checksum(data);
        put_u32(data, at::CHECKSUM, sum);
    }

    /// An encrypted Xbox save is taken only with the layout the title writes: its padded
    /// length, both flags, its format, sane sizes and its header's checksum.
    #[test]
    fn an_encrypted_xbox_save_is_checked_without_its_key() {
        // The three real saves' sizes (packed, file): padded to 16, then 32 bytes.
        for (packed, len) in [(0x45FE4, 0x46010), (0x4C544, 0x4C570), (0x4C52B, 0x4C550)] {
            assert_eq!(HEADER + sealed_len(packed - HEADER), len);
        }
        assert_eq!(sealed_len(32), 32 + 16 + 32, "a whole block of padding when aligned");
        for packed in [1, 15, 16, 17, 1000] {
            placed(&sealed(packed), &placement(3)).unwrap();
        }
        let good = sealed(100);
        let mut cut = good.clone();
        cut.truncate(good.len() - 1);
        let len = cut.len() as u32;
        put_u32(&mut cut, at::LENGTH, len);
        resum(&mut cut);
        assert_eq!(placed(&cut, &placement(3)), Err(Error::Corrupt("encrypted length")));
        let mut longer = good.clone();
        longer.extend_from_slice(&[0; 16]);
        assert_eq!(placed(&longer, &placement(3)), Err(Error::Corrupt("encrypted length")));
        let mut one_flag = good.clone();
        put_u32(&mut one_flag, at::FLAGS, ENCRYPTED);
        resum(&mut one_flag);
        assert_eq!(placed(&one_flag, &placement(3)), Err(Error::Corrupt("encrypted flags")));
        let mut format = good.clone();
        put_u32(&mut format, at::FORMAT, 4);
        resum(&mut format);
        assert_eq!(placed(&format, &placement(3)), Err(Error::Corrupt("header format")));
        let mut huge = good.clone();
        put_u32(&mut huge, at::UNPACKED, u32::MAX);
        resum(&mut huge);
        assert_eq!(placed(&huge, &placement(3)), Err(Error::TooLarge));
        let mut unsummed = good.clone();
        unsummed[at::MISSION] ^= 1;
        assert_eq!(placed(&unsummed, &placement(3)), Err(Error::Corrupt("header checksum")));
    }

    /// LZ4's edges: matches a candidate more than 64 KiB back may not take, literal and match
    /// lengths at 15 and 15 + 255 * k (the extra bytes 255 then 0), and an unpacked size past
    /// the limit.
    #[test]
    fn lz4_edges() {
        let mut seed = 0x9E37_79B9u32;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect()
        };
        // The same 64 bytes 70,000 apart: too far to refer back to.
        let head = noise(64);
        let far = [head.clone(), noise(70_000), head.clone(), noise(64)].concat();
        let packed = lz4::compress(&far);
        assert_eq!(lz4::decompress(&packed, far.len()).unwrap(), far);
        // The window's edge: the same 64 bytes 65,535 back are a match, 65,536 back literals.
        // The zeros between are one match, whose positions take no place in the table.
        let apart = |distance: usize, tail: &[u8]| [head.as_slice(), &vec![0; distance - 64], &head, tail].concat();
        let tail = noise(64);
        let (near, past) = (apart(65_535, &tail), apart(65_536, &tail));
        let (near_packed, past_packed) = (lz4::compress(&near), lz4::compress(&past));
        assert_eq!(lz4::decompress(&near_packed, near.len()).unwrap(), near);
        assert_eq!(lz4::decompress(&past_packed, past.len()).unwrap(), past);
        assert!(near_packed.len() + 50 < past_packed.len(), "{} {}", near_packed.len(), past_packed.len());
        // Lengths around the extension bytes, literals then a run, both ways.
        for lit in [14, 15, 16, 269, 270, 271, 524, 525, 526] {
            for run in [17, 18, 19, 20, 273, 274, 275, 528, 529, 530] {
                let input = [noise(lit), vec![b'z'; run], noise(20)].concat();
                assert_eq!(lz4::decompress(&lz4::compress(&input), input.len()).unwrap(), input, "{lit} {run}");
            }
        }
        // By hand: 15 literals take one extra byte 0; 270 take 255 then 0.
        let fifteen: Vec<u8> = (0..15).collect();
        assert_eq!(lz4::decompress(&[[0xF0, 0].as_slice(), &fifteen].concat(), 15).unwrap(), fifteen);
        let long: Vec<u8> = (0..270u32).map(|i| i as u8).collect();
        assert_eq!(lz4::decompress(&[[0xF0, 255, 0].as_slice(), &long].concat(), 270).unwrap(), long);
        // A match of 19 (15 + 4) takes one extra byte 0, of 274 one 255 then 0.
        let mut block = vec![0x1F, b'q', 1, 0, 0];
        block.extend_from_slice(&[0x00]);
        assert_eq!(lz4::decompress(&block, 20).unwrap(), vec![b'q'; 20]);
        let block = [0x1F, b'q', 1, 0, 255, 0, 0x00];
        assert_eq!(lz4::decompress(&block, 1 + 274).unwrap(), vec![b'q'; 275]);
        // A length that would run past the end of the input or the output.
        assert_eq!(lz4::decompress(&[0xF0, 255, 255, 255], 1000), None);
        assert_eq!(lz4::decompress(&[0x1F, b'q', 1, 0, 255, 255, 255, 0, 0x00], 100), None);
        // An unpacked size in the header past the limit is refused before anything is made.
        let mut data = plain(&synthetic_jsav(4), &Details::named("A"), &placement(1)).unwrap();
        put_u32(&mut data, at::UNPACKED, u32::MAX);
        resum(&mut data);
        assert_eq!(unpack(&data), Err(Error::TooLarge));
    }

    /// The checks against real saves, read from where the caller names
    /// (`CLANCY_TEST_SAVE`: a container's version folder holding `0` and
    /// `1`, never copied into the repository): every checksum the title
    /// wrote is the one computed here, and a plain one unpacks.
    #[test]
    #[ignore]
    fn real_saves_match() {
        let dirs = std::env::var("CLANCY_TEST_SAVE").expect("CLANCY_TEST_SAVE");
        for dir in std::env::split_paths(&dirs) {
            let data = std::fs::read(dir.join("0")).unwrap();
            let blob = std::fs::read(dir.join("1")).unwrap();
            check(&data, &blob).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            placed(&data, &placement(2)).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            if !kind(&data).encrypted() {
                unpack(&data).unwrap();
            }
        }
    }

    /// A decrypted PlayStation 5 `JSAV` (`CLANCY_TEST_JSAV`, a local file
    /// never copied into the repository) packs and unpacks to itself.
    #[test]
    #[ignore]
    fn a_real_jsav_round_trips() {
        let jsav = std::fs::read(std::env::var("CLANCY_TEST_JSAV").expect("CLANCY_TEST_JSAV")).unwrap();
        let data = plain(&jsav, &Details::named("Test"), &placement(9)).unwrap();
        check(&data, &header_blob(&data)).unwrap();
        assert_eq!(unpack(&data).unwrap(), jsav);
    }
}
