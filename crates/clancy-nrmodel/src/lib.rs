//! The neural rendering network's model files, made on the player's computer from the player's own
//! copy of NVIDIA's `nvngx_dlssnr.dll` (310.9.16 or 310.8.0), for the runtime library the
//! launcher puts in `bin\nr` (`clancy_gpu::nrnet`).
//!
//! The DLL is only read, never loaded or run. Its weights sit in PE resources (`WEIGHTS_HT` for
//! the `CC_SILVER_AARDWOLD` network, `WEIGHTS_CC_SMALL_FP8` for `CC_SMALL_FP8`) as a list of named
//! records; each record is copied, or cut into regions and its matrices put back in row order (the
//! DLL keeps them in the tile order of the card's matrix instructions), and the entries are packed
//! into one `NRMODEL1` file. Every entry is checked against the SHA-256 the network's tables give
//! for it, and a file is written only when all of them match, to `<file>.tmp` renamed at the end:
//! the files are the tested model byte for byte, or nothing.
//!
//! - 310.9.16: `CC_SILVER_AARDWOLD.bin` and `CC_SMALL_FP8.bin`;
//! - 310.8.0: `CC_SILVER_AARDWOLD.bin` only.
//!
//! Nothing of NVIDIA's is in this crate: the tables hold layer shapes, entry names and checksums.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

mod silver;
mod small;

/// SHA-256 of `nvngx_dlssnr.dll` 310.9.16 (both networks).
pub const DLL_310_9_16_SHA256: &str = "2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f";
/// SHA-256 of `nvngx_dlssnr.dll` 310.8.0 (`CC_SILVER_AARDWOLD` only).
pub const DLL_310_8_0_SHA256: &str = "e16bcf15e16e13f527491cdf7845b2fe6521a738d8f7c9c721866a8496e1fc8e";
/// SHA-256 of the whole `CC_SILVER_AARDWOLD.bin` made from NVIDIA's own DLL (310.9.16 and 310.8.0
/// hold the same network): the file the runtime was tested with, byte for byte.
pub const MODEL_SILVER_AARDWOLD_SHA256: &str = "2b41c888cf4155b8958c665ba64018ab0bd25c85fc71a2b6db86d0d04d1f7fbd";
/// The largest input read: a wrong file must not exhaust memory (310.8.0 is about 110 MB).
const LARGEST_INPUT: u64 = 1 << 30;

/// Why no model was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

fn fail<T>(why: impl Into<String>) -> Result<T> {
    Err(Error(why.into()))
}

/// The versions of `nvngx_dlssnr.dll` that are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DllVersion {
    V310_9_16,
    V310_8_0,
}

impl DllVersion {
    /// The version of a DLL whose SHA-256 is `sha256` (hex, any case).
    pub fn of_sha256(sha256: &str) -> Option<DllVersion> {
        if sha256.eq_ignore_ascii_case(DLL_310_9_16_SHA256) {
            Some(DllVersion::V310_9_16)
        } else if sha256.eq_ignore_ascii_case(DLL_310_8_0_SHA256) {
            Some(DllVersion::V310_8_0)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DllVersion::V310_9_16 => "310.9.16",
            DllVersion::V310_8_0 => "310.8.0",
        }
    }

    /// The networks this version's DLL holds.
    pub fn networks(self) -> &'static [Network] {
        match self {
            DllVersion::V310_9_16 => &[Network::SilverAardwold, Network::SmallFp8],
            DllVersion::V310_8_0 => &[Network::SilverAardwold],
        }
    }
}

/// One of the networks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// `CC_SILVER_AARDWOLD` (the DLL's preset 1), in both versions.
    SilverAardwold,
    /// `CC_SMALL_FP8` (the DLL's default), in 310.9.16.
    SmallFp8,
}

impl Network {
    /// The model file's name.
    pub fn file_name(self) -> &'static str {
        match self {
            Network::SilverAardwold => "CC_SILVER_AARDWOLD.bin",
            Network::SmallFp8 => "CC_SMALL_FP8.bin",
        }
    }

    /// The SHA-256 of the whole model file, where one is pinned: only those networks are made from a
    /// DLL whose own SHA-256 is not pinned ([`make_models_by_content`]).
    pub fn model_sha256(self) -> Option<&'static str> {
        match self {
            Network::SilverAardwold => Some(MODEL_SILVER_AARDWOLD_SHA256),
            Network::SmallFp8 => None,
        }
    }

    fn resource(self) -> &'static str {
        match self {
            Network::SilverAardwold => "WEIGHTS_HT",
            Network::SmallFp8 => "WEIGHTS_CC_SMALL_FP8",
        }
    }

    fn tables(self) -> Tables {
        match self {
            Network::SilverAardwold => {
                Tables { types: silver::TYPES, layers: silver::LAYERS, entries: silver::ENTRIES, post_block: "block70.layer0.layer" }
            }
            Network::SmallFp8 => {
                Tables { types: small::TYPES, layers: small::LAYERS, entries: small::ENTRIES, post_block: "block30.layer0.layer" }
            }
        }
    }
}

/// A layer of a network's descriptor: its type (an index into the types) and channels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Layer {
    pub block: i32,
    pub layer: i32,
    pub kind: usize,
    pub inputs: i32,
    pub outputs: i32,
}

/// An entry of a model file and its SHA-256.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    pub name: &'static str,
    pub sha256: &'static str,
}

#[derive(Clone, Copy)]
struct Tables {
    types: &'static [&'static str],
    layers: &'static [Layer],
    entries: &'static [Entry],
    /// The record the last block's fixed regions are cut from.
    post_block: &'static str,
}

// --- SHA-256 ---------------------------------------------------------------------

/// The SHA-256 of `data`, as 64 lower-case hex digits, by the system's provider.
pub fn sha256_hex(data: &[u8]) -> String {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut digest = [0u8; 32];
    // Inputs past 1 GiB are refused before this (LARGEST_INPUT).
    let len = u32::try_from(data.len()).expect("under 4 GiB");
    // SAFETY: the system's SHA-256 pseudo-handle, no secret, `data` and a 32-byte output.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, data.as_ptr(), len, digest.as_mut_ptr(), 32) };
    assert!(status == 0, "BCryptHash failed ({status:#x})");
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// --- Bounds-checked little-endian reads --------------------------------------------

/// `data[off..off + size]`, or a format error.
fn checked(data: &[u8], off: u64, size: u64) -> Result<&[u8]> {
    let n = data.len() as u64;
    if off > n || size > n - off {
        return fail(format!("out of bounds: offset={off:#x}, size={size}, buffer={n}"));
    }
    Ok(&data[off as usize..(off + size) as usize])
}

fn le(data: &[u8], off: u64, bytes: u64) -> Result<u64> {
    let s = checked(data, off, bytes)?;
    Ok(s.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b)))
}

fn rd16(d: &[u8], off: u64) -> Result<u16> {
    Ok(le(d, off, 2)? as u16)
}

fn rd32(d: &[u8], off: u64) -> Result<u32> {
    Ok(le(d, off, 4)? as u32)
}

fn rd64(d: &[u8], off: u64) -> Result<u64> {
    le(d, off, 8)
}

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).map_or_else(|| fail("out of bounds: offset overflow"), Ok)
}

// --- PE32+ and its resource tree ----------------------------------------------------

/// Resource entries walked at most, the characters of their names with them (the DLL's tree has a
/// few dozen).
const WALK_BUDGET: u32 = 1 << 16;
/// Sections at most, as Windows takes in a PE file.
const MOST_SECTIONS: u16 = 96;
/// Weight records at most (the DLL has some hundreds): a forged map of millions of tiny ones would
/// take gigabytes to list.
const MOST_RECORDS: usize = 1 << 16;

struct Section {
    rva: u64,
    file_offset: u64,
    file_size: u64,
}

struct Pe<'a> {
    data: &'a [u8],
    sections: Vec<Section>,
    resource_rva: u64,
    resource_size: u64,
}

impl<'a> Pe<'a> {
    fn parse(d: &'a [u8]) -> Result<Pe<'a>> {
        if checked(d, 0, 2)? != b"MZ" {
            return fail("not a PE file");
        }
        let pe = u64::from(rd32(d, 0x3c)?);
        if checked(d, pe, 4)? != b"PE\0\0" {
            return fail("missing PE signature");
        }
        rd16(d, pe + 4)?; // machine
        let count = rd16(d, pe + 6)?;
        if count > MOST_SECTIONS {
            return fail("too many sections");
        }
        let opt = pe + 24;
        let opt_size = u64::from(rd16(d, pe + 20)?);
        if rd16(d, opt)? != 0x20b || opt_size < 144 {
            return fail("expected PE32+ optional header");
        }
        rd64(d, opt + 24)?; // image base
        let resource_rva = u64::from(rd32(d, opt + 128)?);
        let resource_size = u64::from(rd32(d, opt + 132)?);
        let mut sections = Vec::new();
        for i in 0..u64::from(count) {
            let o = opt + opt_size + 40 * i;
            let name = checked(d, o, 8)?;
            let len = name.iter().rposition(|&c| c != 0).map_or(0, |p| p + 1);
            if name[..len].iter().any(|&c| c >= 0x80) {
                return fail("section name is not ASCII");
            }
            rd32(d, o + 8)?; // virtual size
            let (rva, size, raw) = (u64::from(rd32(d, o + 12)?), u64::from(rd32(d, o + 16)?), u64::from(rd32(d, o + 20)?));
            checked(d, raw, size)?;
            sections.push(Section { rva, file_offset: raw, file_size: size });
        }
        Ok(Pe { data: d, sections, resource_rva, resource_size })
    }

    /// The file offset of `size` bytes at `rva`, where a section's file bytes hold them all.
    fn offset(&self, rva: u64, size: u64) -> Result<u64> {
        for s in &self.sections {
            if rva >= s.rva && (rva - s.rva).checked_add(size).is_some_and(|end| end <= s.file_size) {
                return Ok(s.file_offset + (rva - s.rva));
            }
        }
        fail(format!("RVA not backed by file: {rva:#x}, size={size}"))
    }

    /// Every leaf of the resource tree under a directory entry named `resource`.
    fn resources(&self, resource: &str) -> Result<Vec<&'a [u8]>> {
        let mut out = Vec::new();
        if self.resource_rva == 0 {
            return Ok(out);
        }
        let root = self.offset(self.resource_rva, self.resource_size)?;
        let tree = checked(self.data, root, self.resource_size)?;
        let mut active = HashSet::new();
        let mut budget = WALK_BUDGET;
        self.walk(tree, 0, 0, false, resource, &mut active, &mut budget, &mut out)?;
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        tree: &[u8],
        rel: u64,
        depth: u32,
        under: bool,
        resource: &str,
        active: &mut HashSet<u64>,
        budget: &mut u32,
        out: &mut Vec<&'a [u8]>,
    ) -> Result<()> {
        if active.contains(&rel) || depth > 8 {
            return fail("cyclic or excessively deep resource tree");
        }
        let n = u32::from(rd16(tree, rel + 12)?) + u32::from(rd16(tree, rel + 14)?);
        // A tree whose directories share subdirectories is walked once per path: bounded.
        *budget = budget.checked_sub(n).map_or_else(|| fail("resource tree with too many entries"), Ok)?;
        active.insert(rel);
        for i in 0..u64::from(n) {
            let name = rd32(tree, rel + 16 + 8 * i)?;
            let child = rd32(tree, rel + 20 + 8 * i)?;
            let mut named = false;
            if name & 0x8000_0000 != 0 {
                let o = u64::from(name & 0x7fff_ffff);
                let len = u64::from(rd16(tree, o)?);
                *budget = budget.checked_sub(len as u32).map_or_else(|| fail("resource tree with too many entries"), Ok)?;
                let label = checked(tree, o + 2, len * 2)?;
                let units: Vec<u16> = label.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if char::decode_utf16(units.iter().copied()).any(|c| c.is_err()) {
                    return fail("invalid UTF-16 resource name");
                }
                named = units.len() == resource.len() && units.iter().zip(resource.bytes()).all(|(&u, b)| u == u16::from(b));
            } // a numeric id is never the name
            if child & 0x8000_0000 != 0 {
                self.walk(tree, u64::from(child & 0x7fff_ffff), depth + 1, under || named, resource, active, budget, out)?;
            } else {
                let child = u64::from(child);
                let rva = u64::from(rd32(tree, child)?);
                let size = u64::from(rd32(tree, child + 4)?);
                rd32(tree, child + 12)?; // code page, reserved
                let off = self.offset(rva, size)?;
                if under || named {
                    out.push(&self.data[off as usize..(off + size) as usize]);
                }
            }
        }
        active.remove(&rel);
        Ok(())
    }
}

// --- The weight records ----------------------------------------------------------------

struct Record<'a> {
    name: String,
    payload: &'a [u8],
}

fn parse_weights(data: &[u8]) -> Result<Vec<Record<'_>>> {
    let total = rd64(data, 0)?;
    if total != data.len() as u64 {
        return fail(format!("weight map size mismatch: {total} != {}", data.len()));
    }
    let mut p = 8u64;
    let mut records = Vec::new();
    let mut names = HashSet::new();
    while p < total {
        if records.len() == MOST_RECORDS {
            return fail("too many weight records");
        }
        let name_size = rd64(data, p)?;
        p += 8;
        if !(1..=4096).contains(&name_size) {
            return fail("invalid weight name length");
        }
        let Ok(name) = std::str::from_utf8(checked(data, p, name_size)?) else {
            return fail("invalid weight name");
        };
        let name = name.to_owned();
        if !names.insert(name.clone()) {
            return fail(format!("duplicate weight name: {name}"));
        }
        p += name_size;
        let outer_size = rd64(data, p)?;
        p += 8;
        let body = checked(data, p, outer_size)?;
        let (inner_size, raw_size, device) = (rd64(body, 0)?, rd64(body, 8)?, rd32(body, 16)?);
        if inner_size != outer_size {
            return fail(format!("{name}: inner/outer sizes differ"));
        }
        if raw_size == 0 || device > 1 {
            return fail(format!("{name}: empty data or non-host device {device}"));
        }
        let payload = checked(body, 20, raw_size)?;
        rd32(body, add(20, raw_size)?)?; // type id
        rd32(body, add(24, raw_size)?)?; // layout id
        let ndim = rd64(body, add(28, raw_size)?)?;
        if ndim > 32 {
            return fail(format!("{name}: implausible dimension count {ndim}"));
        }
        checked(body, add(36, raw_size)?, 4 * ndim)?; // storage shape
        if 36 + raw_size + 4 * ndim != inner_size {
            return fail(format!("{name}: trailing or missing metadata"));
        }
        records.push(Record { name, payload });
        p += outer_size;
    }
    if p != total {
        return fail("weight map did not end exactly at resource boundary");
    }
    Ok(records)
}

/// Checks the section tables of the CUDA ELF images in the DLL (a damaged DLL stops here).
///
/// In a real DLL the section headers have bytes of their own and the names share at most their
/// endings, so together they stay far below the file. A forged one can point many headers at one
/// table, or many sections at one name: past the file's size in bytes read, it is refused.
fn check_cuda_elfs(data: &[u8]) -> Result<()> {
    let n = data.len() as u64;
    let mut budget = n;
    let mut spend = |bytes: u64| -> Result<()> {
        budget = budget.checked_sub(bytes).map_or_else(|| fail("CUDA ELF sections larger than the file"), Ok)?;
        Ok(())
    };
    let mut start = 0u64;
    while start + 4 <= n {
        let Some(hit) = data[start as usize..].iter().position(|&b| b == 0x7f) else { break };
        start += hit as u64;
        if start + 4 > n {
            break;
        }
        if &data[start as usize..start as usize + 4] != b"\x7fELF" {
            start += 1;
            continue;
        }
        let class = checked(data, start + 4, 2)?;
        if class != [2, 1] || rd16(data, start + 18)? != 190 {
            start += 1;
            continue;
        }
        let shoff = rd64(data, start + 40)?;
        rd32(data, start + 48)?; // flags
        let (entsize, count, strindex) = (rd16(data, start + 58)?, rd16(data, start + 60)?, rd16(data, start + 62)?);
        if entsize != 64 || strindex >= count {
            return fail("invalid CUDA ELF section table");
        }
        spend(64 * u64::from(count))?;
        let mut table = Vec::with_capacity(usize::from(count));
        for i in 0..u64::from(count) {
            let o = add(add(start, shoff)?, 64 * i)?;
            checked(data, o, 64)?;
            table.push((rd32(data, o)?, rd32(data, o + 4)?, rd64(data, o + 24)?, rd64(data, o + 32)?));
        }
        let (_, _, str_off, str_size) = table[usize::from(strindex)];
        let strings = checked(data, add(start, str_off)?, str_size)?;
        let mut extent = add(shoff, 64 * u64::from(count))?;
        for &(name, kind, offset, size) in &table {
            let name = name as usize;
            if name >= strings.len() {
                return fail("invalid ELF section name offset");
            }
            let Some(end) = strings[name..].iter().position(|&c| c == 0) else {
                return fail("unterminated ELF section name");
            };
            spend(end as u64)?;
            if strings[name..name + end].iter().any(|&c| c >= 0x80) {
                return fail("ELF section name is not ASCII");
            }
            if kind != 8 {
                // SHT_NOBITS has no bytes in the file.
                checked(data, add(start, offset)?, size)?;
                extent = extent.max(add(offset, size)?);
            }
        }
        checked(data, start, extent)?;
        start += 1;
    }
    Ok(())
}

// --- The entries, each made on demand from its record ----------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// `payload[a..b]`, clamped to the payload.
    Copy,
    /// A matrix of the fused Swin layers, tiles grouped by `inner`.
    SwinDeswizzle,
    /// A matrix kept as consecutive 16 x 32 slices.
    SliceDeswizzle,
    /// One of the three 1024 x 1024 matrices of a ViT QKV record.
    VitQkv,
    /// The last block's out projection, FP16 16 x 32 from two B fragments.
    PostOutProject,
}

#[derive(Debug, Clone, Copy)]
struct Producer<'a> {
    op: Op,
    p: &'a [u8],
    a: i64,
    b: i64,
    n: usize,
    k: usize,
    inner: usize,
    which: usize,
}

impl<'a> Producer<'a> {
    fn new(op: Op, p: &'a [u8]) -> Self {
        Producer { op, p, a: 0, b: 0, n: 0, k: 0, inner: 0, which: 0 }
    }

    fn size(&self) -> usize {
        match self.op {
            Op::Copy | Op::PostOutProject => {
                let n = self.p.len() as i64;
                let (lo, hi) = (self.a.min(n), self.b.min(n));
                if hi > lo { (hi - lo) as usize } else { 0 }
            }
            Op::VitQkv => 1024 * 1024,
            Op::SwinDeswizzle | Op::SliceDeswizzle => self.n * self.k,
        }
    }

    /// Calls `f(out, src)` for every byte of the entry: its index in the entry and in the record.
    fn map(&self, mut f: impl FnMut(usize, usize)) {
        let (n_, k_, base) = (self.n, self.k, self.a as usize);
        match self.op {
            Op::Copy => {
                for i in 0..self.size() {
                    f(i, base + i);
                }
            }
            Op::SwinDeswizzle => {
                let (inner, kg) = (self.inner, k_ / 32);
                let (st_k, st_o) = (512 * inner, 512 * inner * kg);
                for t in 0..n_ / 16 {
                    for g in 0..kg {
                        let off = base + (t % inner) * 512 + g * st_k + (t / inner) * st_o;
                        for half in 0..2 {
                            for n in 0..8 {
                                for k in 0..32 {
                                    let lane = 4 * n + (k % 8) / 2;
                                    let byte = 2 * (k / 8) + k % 2;
                                    let row = t * 16 + half * 8 + n;
                                    f(row * k_ + g * 32 + k, off + lane * 16 + half * 8 + byte);
                                }
                            }
                        }
                    }
                }
            }
            Op::SliceDeswizzle => {
                let (ngrp, kgrp) = (n_ / 16, k_ / 32);
                for s in 0..ngrp * kgrp {
                    let (ng, kgi) = (s % ngrp, s / ngrp);
                    let off = base + s * 512;
                    for half in 0..2 {
                        for lane in 0..32 {
                            let n = ng * 16 + half * 8 + lane / 4;
                            let src = off + lane * 16 + half * 8;
                            for byte in 0..8 {
                                let k = 8 * (byte >> 1) + 2 * (lane % 4) + (byte & 1);
                                f(n * k_ + kgi * 32 + k, src + byte);
                            }
                        }
                    }
                }
            }
            Op::VitQkv => {
                for row in 0..1024usize {
                    for k in 0..1024usize {
                        let b2 = (k & 1)
                            | ((k >> 1 & 1) << 4)
                            | ((k >> 2 & 1) << 5)
                            | ((k >> 3 & 1) << 1)
                            | ((k >> 4 & 1) << 2)
                            | ((row & 1) << 6)
                            | ((row >> 1 & 1) << 7)
                            | ((row >> 2 & 1) << 8)
                            | ((row >> 3 & 1) << 3)
                            | ((row >> 4 & 1) << 9);
                        let tile = (row >> 5) | ((k >> 5) << 5);
                        f(row * 1024 + k, 128 + (3 * tile + self.which) * 1024 + b2);
                    }
                }
            }
            Op::PostOutProject => {
                for n in 0..16usize {
                    for k in 0..32usize {
                        let i = (k / 16) * 256 + 32 * (n % 8) + 8 * ((k % 8) / 2) + 4 * (n / 8) + k % 2 + 2 * ((k % 16) / 8);
                        f(2 * (n * 32 + k), base + 2 * i);
                        f(2 * (n * 32 + k) + 1, base + 2 * i + 1);
                    }
                }
            }
        }
    }

    fn produce(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.size()];
        let p = self.p;
        self.map(|o, s| out[o] = p[s]);
        out
    }
}

type Plan<'a> = BTreeMap<String, Producer<'a>>;

fn copy_of(p: &[u8], a: i64, b: i64) -> Result<Producer<'_>> {
    if a < 0 || b < 0 {
        return fail("negative region bound");
    }
    Ok(Producer { a, b, ..Producer::new(Op::Copy, p) })
}

fn swin_deswizzle<'a>(p: &'a [u8], base: i64, n: usize, k: usize, inner: usize, what: &str) -> Result<Producer<'a>> {
    let kg = k / 32;
    if n / 16 > 0 && kg > 0 {
        if inner == 0 {
            return fail(format!("{what}: zero inner tile count"));
        }
        let (st_k, st_o) = (512 * inner as u64, 512 * inner as u64 * kg as u64);
        let last = (0..(n / 16) as u64)
            .map(|t| base as u64 + (t % inner as u64) * 512 + (kg as u64 - 1) * st_k + (t / inner as u64) * st_o)
            .max()
            .unwrap_or(0);
        if last + 512 > p.len() as u64 {
            return fail(format!("{what}: matrix reads past the record"));
        }
    }
    Ok(Producer { a: base, n, k, inner, ..Producer::new(Op::SwinDeswizzle, p) })
}

fn slice_deswizzle<'a>(p: &'a [u8], base: i64, n: usize, k: usize, what: &str) -> Result<Producer<'a>> {
    let slices = (n / 16) as u64 * (k / 32) as u64;
    if slices > 0 && base as u64 + slices * 512 > p.len() as u64 {
        return fail(format!("{what}: matrix reads past the record"));
    }
    Ok(Producer { a: base, n, k, ..Producer::new(Op::SliceDeswizzle, p) })
}

/// `block<b>.layer<l>.layer`: `Some((b, l))`, each `None` past `i32` (no such layer).
fn parse_block_layer(s: &str) -> Option<(Option<i32>, Option<i32>)> {
    let rest = s.strip_prefix("block")?;
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    let nb = digits(rest);
    if nb == 0 {
        return None;
    }
    let (b, rest) = rest.split_at(nb);
    let rest = rest.strip_prefix(".layer")?;
    let nl = digits(rest);
    if nl == 0 {
        return None;
    }
    let (l, rest) = rest.split_at(nl);
    if rest != ".layer" {
        return None;
    }
    let num = |t: &str| t.parse::<u64>().ok().and_then(|v| i32::try_from(v).ok());
    Some((num(b), num(l)))
}

struct Layers {
    by_key: HashMap<(i32, i32), Layer>,
    types: &'static [&'static str],
}

impl Layers {
    fn new(t: &Tables) -> Layers {
        Layers { by_key: t.layers.iter().map(|l| ((l.block, l.layer), *l)).collect(), types: t.types }
    }

    fn at(&self, key: (Option<i32>, Option<i32>)) -> Result<(Layer, &'static str)> {
        match key {
            (Some(b), Some(l)) => match self.by_key.get(&(b, l)) {
                Some(layer) => Ok((*layer, self.types[layer.kind])),
                None => fail(format!("descriptor has no layer block{b}.layer{l}")),
            },
            _ => fail("descriptor has no such layer"),
        }
    }
}

fn plan_swin_family<'a>(records: &[Record<'a>], layers: &Layers, plan: &mut Plan<'a>) -> Result<()> {
    for r in records {
        let Some(key) = parse_block_layer(&r.name) else { continue };
        let (l, kind) = layers.at(key)?;
        let (ci, co) = (l.inputs as i64, l.outputs as i64);
        let c = ci.min(co);
        let family = kind
            .strip_prefix("CCTinlayoutFusedSwin")
            .is_some_and(|t| t.len() == 2 && t.as_bytes()[0].is_ascii_digit() && t.as_bytes()[1] == b'H');
        if !family || c > 256 || (ci != co && ci.max(co) != 2 * c) {
            continue;
        }
        let heads = c / 32;
        if heads == 0 {
            return fail(format!("{}: region law divides by zero heads", r.name));
        }
        struct Reg {
            name: &'static str,
            a: i64,
            b: i64,
            n: i64,
            k: i64,
            inner: i64,
            matrix: bool,
        }
        let mut regs: Vec<Reg> = Vec::new();
        let mut off = 0i64;
        let mut addr = |name: &'static str, size: i64, m: Option<(i64, i64, i64)>| {
            let (n, k, inner) = m.unwrap_or((0, 0, 0));
            regs.push(Reg { name, a: off, b: off + size, n, k, inner, matrix: m.is_some() });
            off += size;
        };
        let h = 4 * c;
        if heads == 1 {
            addr("mlp_expand", c * h, Some((h, c, h / 16)));
            addr("mlp_contract", c * h, Some((c, h, c / 16)));
        } else {
            addr("mlp_expand", c * h, Some((h, c, (h / heads) / 16)));
            addr("mlp_mid", c * h / heads, Some((c, h / heads, (c / heads) / 16)));
            addr("mlp_contract", c * c, Some((c, c, c / 16)));
        }
        let resample = if ci != 0 && ci != co { ci * co } else { 0 };
        let up = resample != 0 && co < ci;
        if up {
            addr("resample", resample, Some((co, ci, co / 16)));
        }
        addr("residual_scale", 2 * c + 32, None);
        if up {
            addr("upsample_gain", if c == 32 { 2 * c } else { 2 * c - 32 }, None);
        }
        addr("qkv", 3 * c * c, Some((3 * c, c, (3 * c) / 16)));
        addr("attn_pos_bias", heads * 8192, None);
        addr("scalars_b", 16.max(4 * heads), None);
        addr("attn_out_proj", c * c, Some((c, c, c / 16)));
        if resample != 0 && !up {
            addr("attn_residual_scale", 2 * c, None);
            addr("resample", resample, Some((co, ci, co / 16)));
            if c == 32 {
                addr("tail", 16, None);
            }
        } else {
            addr("attn_residual_scale", 2 * c + 16, None);
        }
        if regs.last().is_none_or(|g| g.b as u64 != r.payload.len() as u64) {
            continue; // the region law does not fit this record
        }
        for g in &regs {
            let file = format!("unpacked/{}.{}.bin", r.name, g.name);
            let producer = if g.matrix {
                swin_deswizzle(r.payload, g.a, g.n as usize, g.k as usize, g.inner as usize, &file)?
            } else {
                copy_of(r.payload, g.a, g.b)?
            };
            plan.insert(file, producer);
        }
    }
    Ok(())
}

fn plan_splitswin<'a>(records: &[Record<'a>], layers: &Layers, plan: &mut Plan<'a>) -> Result<()> {
    #[derive(Clone, Copy)]
    enum Kind {
        M,
        F16,
        Raw,
    }
    use Kind::*;
    let layout = |kind: &str| -> Option<&'static [(&'static str, Kind, i64, i64, i64)]> {
        Some(match kind {
            "CCSplitSwin16HFfwd" => &[("ffwd_a", M, 0, 512, 512), ("ffwd_b", M, 262144, 512, 512)],
            "CCSplitSwin16HFfwdProj" | "CCSplitSwin16HProj" | "CCSplitSwin16HProjPool" => {
                &[("weight", M, 0, 512, 512), ("skip_weight", F16, 262144, 512, 0)]
            }
            "CCSplitSwin16HQKVAttn" => {
                &[("qkv", M, 0, 1536, 512), ("attn_pos_bias", F16, 786432, 65536, 0), ("tail", Raw, 917504, 64, 0)]
            }
            "CCSplitSwin16HFinalHead" => &[("weight", M, 0, 1024, 512), ("tail", Raw, 524288, 16, 0)],
            "CCDecInputUpsample" => &[("weight", M, 0, 512, 1024), ("skip_weight", F16, 524288, 512, 0)],
            _ => return None,
        })
    };
    for r in records {
        let Some(key) = parse_block_layer(&r.name) else { continue };
        let Some(parts) = layout(layers.at(key)?.1) else { continue };
        for &(name, kind, off, a, b) in parts {
            let file = format!("unpacked-splitswin/{}.{name}.bin", r.name);
            let producer = match kind {
                M => slice_deswizzle(r.payload, off, a as usize, b as usize, &file)?,
                F16 => {
                    if (off + 2 * a) as u64 > r.payload.len() as u64 {
                        return fail(format!("{file}: FP16 region past the record"));
                    }
                    copy_of(r.payload, off, off + 2 * a)?
                }
                Raw => copy_of(r.payload, off, off + a)?,
            };
            plan.insert(file, producer);
        }
    }
    Ok(())
}

fn plan_vit<'a>(records: &[Record<'a>], layers: &Layers, plan: &mut Plan<'a>) -> Result<()> {
    // (N, K, header, tail, split)
    let layout = |kind: &str| -> Option<(usize, usize, i64, i64, u32)> {
        Some(match kind {
            "CCVit1DQKV" => (3072, 1024, 128, 0, 3),
            "CCVit1DFfnExpand" => (4096, 1024, 0, 0, 1),
            "CCVit1DFfnContract" => (1024, 4096, 0, 1024, 1),
            "CCVit1DProjection" => (1024, 1024, 0, 1024, 1),
            _ => return None,
        })
    };
    for r in records {
        let Some(key) = parse_block_layer(&r.name) else { continue };
        let Some((n, k, head, tail, split)) = layout(layers.at(key)?.1) else { continue };
        let stem = format!("unpacked-vit/{}.", r.name);
        if head != 0 {
            plan.insert(format!("{stem}header.bin"), copy_of(r.payload, 0, head)?);
        }
        if split == 3 {
            if 128 + 3 * 1024 * 1024 > r.payload.len() as u64 {
                return fail(format!("{stem}qkv: matrix reads past the record"));
            }
            for (which, q) in ["q", "k", "v"].into_iter().enumerate() {
                plan.insert(format!("{stem}{q}.bin"), Producer { which, ..Producer::new(Op::VitQkv, r.payload) });
            }
        } else {
            plan.insert(format!("{stem}weight.bin"), slice_deswizzle(r.payload, head, n, k, &format!("{stem}weight"))?);
        }
        if tail != 0 {
            let a = head + (n * k) as i64;
            let b = a + 2 * tail;
            if b as u64 > r.payload.len() as u64 {
                return fail(format!("{stem}skip_weight: FP16 region past the record"));
            }
            plan.insert(format!("{stem}skip_weight.bin"), copy_of(r.payload, a, b)?);
        }
    }
    Ok(())
}

/// A fixed region of the first or last block: `m` an e4m3 matrix, `o` the out projection, `r` raw.
struct FixedReg {
    name: &'static str,
    a: i64,
    b: i64,
    n: usize,
    k: usize,
    inner: usize,
    kind: char,
}

const fn reg(name: &'static str, a: i64, b: i64, n: usize, k: usize, inner: usize, kind: char) -> FixedReg {
    FixedReg { name, a, b, n, k, inner, kind }
}

fn plan_fixed<'a>(records: &[Record<'a>], record: &str, dir: &str, regs: &[FixedReg], plan: &mut Plan<'a>) -> Result<()> {
    let Some(r) = records.iter().find(|x| x.name == record) else {
        return fail(format!("no weight record {record}"));
    };
    let last = regs.last().map_or(0, |g| g.b);
    if last as u64 != r.payload.len() as u64 {
        return fail(format!("{record}: region map gives {last}, record is {}", r.payload.len()));
    }
    let mut bad = 0;
    for g in regs {
        let file = format!("{dir}/{record}.{}.bin", g.name);
        let producer = match g.kind {
            'm' => {
                let p = swin_deswizzle(r.payload, g.a, g.n, g.k, g.inner, &file)?;
                // An e4m3 NaN: the map is wrong.
                if p.produce().iter().any(|&x| x == 0x7f || x == 0xff) {
                    bad += 1;
                }
                p
            }
            'o' => Producer { op: Op::PostOutProject, ..copy_of(r.payload, g.a, g.b)? },
            _ => copy_of(r.payload, g.a, g.b)?,
        };
        plan.insert(file, producer);
    }
    if bad > 0 {
        return fail(format!("{record}: {bad} e4m3 matrix regions contain NaN: the region map is wrong"));
    }
    Ok(())
}

fn plan_preblock<'a>(records: &[Record<'a>], plan: &mut Plan<'a>) -> Result<()> {
    const C: usize = 32;
    const H: usize = 4 * C;
    let regs = [
        reg("mlp_expand", 0, 4096, H, C, H / 16, 'm'),
        reg("mlp_contract", 4096, 8192, C, H, C / 16, 'm'),
        reg("input_lift", 8208, 9232, 32, 16, 0, 'r'),
        reg("residual_scale", 9232, 9312, 0, 0, 0, 'r'),
        reg("qkv", 9312, 12384, 3 * C, C, 3 * C / 16, 'm'),
        reg("attn_pos_bias", 12384, 20576, 0, 0, 0, 'r'),
        reg("scalars_b", 20576, 20592, 0, 0, 0, 'r'),
        reg("attn_out_proj", 20592, 21616, C, C, C / 16, 'm'),
        reg("attn_residual_scale", 21616, 21696, 0, 0, 0, 'r'),
    ];
    plan_fixed(records, "block0.layer0.layer", "unpacked-preblock", &regs, plan)
}

fn plan_postblock<'a>(records: &[Record<'a>], record: &str, plan: &mut Plan<'a>) -> Result<()> {
    const C: usize = 32;
    const H: usize = 4 * C;
    let regs = [
        reg("mlp_expand", 0, 4096, H, C, H / 16, 'm'),
        reg("mlp_contract", 4096, 8192, C, H, C / 16, 'm'),
        reg("residual_scale", 8208, 8272, 0, 0, 0, 'r'),
        reg("main_gain", 8272, 8336, 0, 0, 0, 'r'),
        reg("skip_gain", 8336, 8400, 0, 0, 0, 'r'),
        reg("qkv", 8400, 11472, 3 * C, C, 3 * C / 16, 'm'),
        reg("attn_pos_bias", 11472, 19664, 0, 0, 0, 'r'),
        reg("scalars_b", 19664, 19680, 0, 0, 0, 'r'),
        reg("attn_out_proj", 19680, 20704, C, C, C / 16, 'm'),
        reg("attn_residual_scale", 20704, 20784, 0, 0, 0, 'r'),
        reg("out_project", 20784, 21808, 16, 32, 0, 'o'),
    ];
    plan_fixed(records, record, "unpacked-postblock", &regs, plan)
}

// --- The model file ----------------------------------------------------------------------

/// Packs `entries` from `plan` into an `NRMODEL1` file: the index (magic, count, 0, then each
/// entry's name length, name, offset and size), each entry at a 256-byte boundary. Every entry
/// is checked against its SHA-256 first; any that differs and nothing is made.
fn pack(plan: &Plan<'_>, entries: &[Entry]) -> Result<Vec<u8>> {
    let producers: Vec<&Producer<'_>> = entries
        .iter()
        .map(|e| plan.get(e.name).map_or_else(|| fail(format!("missing {}", e.name)), Ok))
        .collect::<Result<_>>()?;
    let mut index = b"NRMODEL1".to_vec();
    index.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    index.extend_from_slice(&0u32.to_le_bytes());
    let header = index.len() + entries.iter().map(|e| 4 + e.name.len() + 16).sum::<usize>();
    let align = |v: u64| v.div_ceil(256) * 256;
    let mut offsets = Vec::with_capacity(entries.len());
    let mut off = align(header as u64);
    for (e, p) in entries.iter().zip(&producers) {
        let size = p.size() as u64;
        offsets.push(off);
        index.extend_from_slice(&(e.name.len() as u32).to_le_bytes());
        index.extend_from_slice(e.name.as_bytes());
        index.extend_from_slice(&off.to_le_bytes());
        index.extend_from_slice(&size.to_le_bytes());
        off = align(off + size);
    }
    let mut file = index;
    let mut bad = 0usize;
    let mut first_bad = "";
    for ((e, p), &at) in entries.iter().zip(&producers).zip(&offsets) {
        let blob = p.produce();
        if !sha256_hex(&blob).eq_ignore_ascii_case(e.sha256) {
            if bad == 0 {
                first_bad = e.name;
            }
            bad += 1;
        }
        if bad > 0 || blob.is_empty() {
            continue;
        }
        file.resize(at as usize, 0);
        file.extend_from_slice(&blob);
    }
    if bad > 0 {
        return fail(format!("{bad} weight files differ from the tested model, first: {first_bad}"));
    }
    Ok(file)
}

/// The model file of `network` from the bytes of `nvngx_dlssnr.dll`.
fn build_with(dll: &[u8], network: Network, tables: &Tables) -> Result<Vec<u8>> {
    let records = (|| {
        let pe = Pe::parse(dll)?;
        let found = pe.resources(network.resource())?;
        let [weights] = found.as_slice() else {
            return fail(format!("expected exactly one {} resource", network.resource()));
        };
        let records = parse_weights(weights)?;
        check_cuda_elfs(dll)?;
        for r in &records {
            // Names stay names, never paths.
            let safe = !r.name.is_empty()
                && r.name != "."
                && r.name != ".."
                && r.name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'));
            if !safe {
                return fail("unsafe extraction name");
            }
        }
        Ok(records)
    })()
    .map_err(|e| {
        let hint = if dll.starts_with(b"PK\x03\x04") { " This is a zip: extract nvngx_dlssnr.dll from it first." } else { "" };
        Error(format!("cannot read the weights (needs nvngx_dlssnr.dll 310.9.16 or 310.8.0): {e}.{hint}"))
    })?;
    let mut plan = Plan::new();
    for r in &records {
        plan.insert(format!("inventory/weights/{}.bin", r.name), copy_of(r.payload, 0, r.payload.len() as i64)?);
    }
    let layers = Layers::new(tables);
    plan_swin_family(&records, &layers, &mut plan)?;
    plan_splitswin(&records, &layers, &mut plan)?;
    plan_vit(&records, &layers, &mut plan)?;
    plan_preblock(&records, &mut plan)?;
    plan_postblock(&records, tables.post_block, &mut plan)?;
    pack(&plan, tables.entries)
}

/// The model file of `network` from the bytes of `nvngx_dlssnr.dll`, checked entry by entry
/// (reached from outside through [`make_models`], which takes only the two pinned DLLs, and
/// [`models_by_content`], which takes any file and checks the whole model against its pinned sum).
pub(crate) fn build(dll: &[u8], network: Network) -> Result<Vec<u8>> {
    build_with(dll, network, &network.tables())
}

/// The version of the DLL at `path`, by its SHA-256, and its bytes.
pub fn read_dll(path: &Path) -> Result<(DllVersion, Vec<u8>)> {
    let data = read_bounded(path)?;
    let sha = sha256_hex(&data);
    match DllVersion::of_sha256(&sha) {
        Some(v) => Ok((v, data)),
        None if data.starts_with(b"PK\x03\x04") => fail("this is a zip: extract nvngx_dlssnr.dll from it first"),
        None => fail(format!("not nvngx_dlssnr.dll 310.9.16 or 310.8.0 (SHA-256 {sha})")),
    }
}

/// Makes every model the DLL at `dll` holds in the folder `out` (which must exist): each written
/// to `<name>.tmp` and renamed when whole. The files made.
pub fn make_models(dll: &Path, out: &Path) -> Result<Vec<PathBuf>> {
    if !out.is_dir() {
        return fail(format!("no such output folder: {}", out.display()));
    }
    let (version, data) = read_dll(dll)?;
    let files = version.networks().iter().map(|&network| Ok((network, build(&data, network)?))).collect::<Result<Vec<_>>>()?;
    write_models(out, &files)
}

/// The bytes of the file at `path`, refused past [`LARGEST_INPUT`] before anything is read.
fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    let size = std::fs::metadata(path).map_err(|e| Error(format!("{}: {e}", path.display())))?.len();
    if size > LARGEST_INPUT {
        return fail(format!("{} is over 1 GiB: not nvngx_dlssnr.dll", path.display()));
    }
    std::fs::read(path).map_err(|e| Error(format!("{}: {e}", path.display())))
}

/// The models of `data`, a DLL whose own SHA-256 is not one pinned (a copy whose code was changed,
/// or whose signature does not hold): each network that has a pinned model SHA-256
/// ([`Network::model_sha256`]), built and checked entry by entry, then whole against that SHA-256.
/// `CC_SILVER_AARDWOLD` must be among them, or nothing is taken.
pub fn models_by_content(data: &[u8]) -> Result<Vec<(Network, Vec<u8>)>> {
    if data.starts_with(b"PK\x03\x04") {
        return fail("this is a zip: extract nvngx_dlssnr.dll from it first");
    }
    let mut files = Vec::new();
    for network in [Network::SilverAardwold, Network::SmallFp8] {
        let Some(want) = network.model_sha256() else { continue };
        match build(data, network) {
            Ok(file) => {
                let sha = sha256_hex(&file);
                if !sha.eq_ignore_ascii_case(want) {
                    return fail(format!("{}: SHA-256 {sha}, not the tested model's", network.file_name()));
                }
                files.push((network, file));
            }
            Err(e) if network == Network::SilverAardwold => return Err(e),
            Err(_) => {}
        }
    }
    Ok(files)
}

/// [`models_by_content`] of the DLL at `dll`, written to `out` (which must exist) as
/// [`make_models`] writes them. The files made.
pub fn make_models_by_content(dll: &Path, out: &Path) -> Result<Vec<PathBuf>> {
    if !out.is_dir() {
        return fail(format!("no such output folder: {}", out.display()));
    }
    let data = read_bounded(dll)?;
    write_models(out, &models_by_content(&data)?)
}

/// Each file to `<name>.tmp` in `out`, renamed when whole.
fn write_models(out: &Path, files: &[(Network, Vec<u8>)]) -> Result<Vec<PathBuf>> {
    let mut made = Vec::new();
    for (network, file) in files {
        let path = out.join(network.file_name());
        let tmp = out.join(format!("{}.tmp", network.file_name()));
        let written = std::fs::write(&tmp, file).and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return fail(format!("{}: {e}", path.display()));
        }
        made.push(path);
    }
    Ok(made)
}

/// Whether `data` is a whole `NRMODEL1` file: its index read, each entry inside the file, in
/// order, the last one ending at the file's end (a truncated copy is not).
pub fn is_model_file(data: &[u8]) -> bool {
    (|| -> Result<bool> {
        if checked(data, 0, 8)? != b"NRMODEL1" {
            return Ok(false);
        }
        let count = u64::from(rd32(data, 8)?);
        if count == 0 || count > 65536 || rd32(data, 12)? != 0 {
            return Ok(false);
        }
        let n = data.len() as u64;
        let (mut p, mut end, mut first) = (16u64, 0u64, n);
        for i in 0..count {
            let len = u64::from(rd32(data, p)?);
            if len == 0 || len > 4096 {
                return Ok(false);
            }
            p += 4 + len;
            let (offset, size) = (rd64(data, p)?, rd64(data, p + 8)?);
            p += 16;
            if i == 0 {
                first = offset;
            }
            if size > 0 {
                if offset < end || offset > n || size > n - offset {
                    return Ok(false);
                }
                end = offset + size;
            }
        }
        Ok(p <= first && end == n)
    })()
    .unwrap_or(false)
}

#[cfg(test)]
mod tests;
