//! Cached preview textures for the launcher's controller visual style selector,
//! including runtime BC7 + `SW_64KB_S` decoding of the game's own `platform.ttpf`.

use std::collections::HashMap;
use std::path::Path;

use clancy_core::controller::{ControllerStyle, decode_png_rgba};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

/// Cached `egui::TextureHandle` previews for every concrete [`ControllerStyle`].
#[derive(Default)]
pub struct Cache {
    textures: HashMap<ControllerStyle, TextureHandle>,
    game_dir: String,
    xbox_attempted: bool,
}

impl Cache {
    /// Returns the cached `1024x512` texture preview for `style`, decoding on first use.
    pub fn texture(&mut self, ctx: &egui::Context, style: ControllerStyle, game_dir: &str) -> Option<&TextureHandle> {
        if style == ControllerStyle::Xbox {
            let trimmed = game_dir.trim();
            if self.game_dir != trimmed {
                self.game_dir = trimmed.to_owned();
                self.xbox_attempted = false;
                self.textures.remove(&ControllerStyle::Xbox);
            }
            if !self.xbox_attempted {
                self.xbox_attempted = true;
                if let Some((w, h, rgba)) = load_game_xbox_diagram(Path::new(trimmed)) {
                    let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    let tex = ctx.load_texture("ctrl_xbox", image, TextureOptions::LINEAR);
                    self.textures.insert(ControllerStyle::Xbox, tex);
                }
            }
            return self.textures.get(&ControllerStyle::Xbox);
        }

        if !self.textures.contains_key(&style)
            && let Some(bytes) = style.png_bytes()
            && let Some((w, h, rgba)) = decode_png_rgba(bytes)
        {
            let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            let tex = ctx.load_texture(format!("ctrl_{}", style.key()), image, TextureOptions::LINEAR);
            self.textures.insert(style, tex);
        }
        self.textures.get(&style)
    }
}

/// Decodes `<game_dir>\data\ttdb\ui\platform.ttpf` (`RDS5` / `ETPF` + zlib + `SW_64KB_S` + BC7)
/// into `(1024, 512, rgba8)`.
pub fn load_game_xbox_diagram(game_dir: &Path) -> Option<(u32, u32, Vec<u8>)> {
    if game_dir.as_os_str().is_empty() {
        return None;
    }
    let path = game_dir.join("data").join("ttdb").join("ui").join("platform.ttpf");
    let data = std::fs::read(path).ok()?;
    decode_platform_ttpf(&data)
}

fn decode_platform_ttpf(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.len() <= 0x1102 || &data[0..4] != b"RDS5" || &data[0x100..0x104] != b"ETPF" {
        return None;
    }
    const WIDTH: usize = 1024;
    const HEIGHT: usize = 512;
    const DETILED_LEN: usize = 524_288; // 256 * 128 * 16 BC7 bytes

    let mut tiled = vec![0u8; DETILED_LEN];
    let (done, code) = zlib_rs::decompress_slice(&mut tiled, &data[0x1100..], zlib_rs::InflateConfig::default());
    if code != zlib_rs::ReturnCode::Ok || done.len() != DETILED_LEN {
        return None;
    }

    let mut rgba = vec![0u8; WIDTH * HEIGHT * 4];
    for by in 0..(HEIGHT / 4) {
        let ty = by >> 6;
        let ly = by & 63;
        for bx in 0..(WIDTH / 4) {
            let tx = bx >> 6;
            let lx = bx & 63;
            let off = (ty * 4 + tx) * 65536 + sw64s_offset(lx, ly);
            let block: &[u8; 16] = tiled.get(off..off + 16)?.try_into().ok()?;
            let pixels = decode_bc7_block(block);
            for py in 0..4 {
                let dst_y = by * 4 + py;
                let dst_off = (dst_y * WIDTH + bx * 4) * 4;
                for px in 0..4 {
                    let p = pixels[py * 4 + px];
                    rgba[dst_off + px * 4..dst_off + px * 4 + 4].copy_from_slice(&p);
                }
            }
        }
    }
    Some((WIDTH as u32, HEIGHT as u32, rgba))
}

/// RDNA2 `SW_64KB_S` 16-byte-element byte offset inside a 64x64-element tile.
fn sw64s_offset(x: usize, y: usize) -> usize {
    ((y & 1) << 4)
        | (((y >> 1) & 1) << 5)
        | ((x & 1) << 6)
        | (((x >> 1) & 1) << 7)
        | (((y >> 2) & 1) << 8)
        | (((x >> 2) & 1) << 9)
        | (((y >> 3) & 1) << 10)
        | (((x >> 3) & 1) << 11)
        | (((y >> 4) & 1) << 12)
        | (((x >> 4) & 1) << 13)
        | (((y >> 5) & 1) << 14)
        | (((x >> 5) & 1) << 15)
}

// --- Pure-Rust BC7 (BPTC) modes 0..7 decoder ---

struct BitReader<'a> {
    data: &'a [u8; 16],
    bit: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8; 16]) -> Self {
        Self { data, bit: 0 }
    }

    fn read(&mut self, count: usize) -> u8 {
        let mut val = 0u8;
        for i in 0..count {
            let b = self.bit + i;
            let bit = (self.data[b >> 3] >> (b & 7)) & 1;
            val |= bit << i;
        }
        self.bit += count;
        val
    }
}

const WEIGHTS2: [u16; 4] = [0, 21, 43, 64];
const WEIGHTS3: [u16; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const WEIGHTS4: [u16; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

const PARTITIONS_2: [[u8; 16]; 64] = [
    [0,0,1,1,0,0,1,1,0,0,1,1,0,0,1,1], [0,0,0,1,0,0,0,1,0,0,0,1,0,0,0,1],
    [0,1,1,1,0,1,1,1,0,1,1,1,0,1,1,1], [0,0,0,1,0,0,1,1,0,0,1,1,0,1,1,1],
    [0,0,0,0,0,0,0,1,0,0,0,1,0,0,1,1], [0,0,1,1,0,1,1,1,0,1,1,1,1,1,1,1],
    [0,0,0,1,0,0,1,1,0,1,1,1,1,1,1,1], [0,0,0,0,0,0,0,1,0,0,1,1,0,1,1,1],
    [0,0,0,0,0,0,0,0,0,0,0,1,0,0,1,1], [0,0,1,1,0,1,1,1,1,1,1,1,1,1,1,1],
    [0,0,0,0,0,0,0,1,0,1,1,1,1,1,1,1], [0,0,0,0,0,0,0,0,0,0,0,1,0,1,1,1],
    [0,0,0,1,0,1,1,1,1,1,1,1,1,1,1,1], [0,0,0,0,0,0,0,0,1,1,1,1,1,1,1,1],
    [0,0,0,0,1,1,1,1,1,1,1,1,1,1,1,1], [0,0,0,0,0,0,0,0,0,0,0,0,1,1,1,1],
    [0,0,0,0,1,0,0,0,1,1,1,0,1,1,1,1], [0,1,1,1,0,0,0,1,0,0,0,0,0,0,0,0],
    [0,0,0,0,0,0,0,0,1,0,0,0,1,1,1,0], [0,1,1,1,0,0,1,1,0,0,0,1,0,0,0,0],
    [0,0,1,1,0,0,0,1,0,0,0,0,0,0,0,0], [0,0,0,0,1,0,0,0,1,1,0,0,1,1,1,0],
    [0,0,0,0,0,0,0,0,1,0,0,0,1,1,0,0], [0,1,1,1,0,0,1,1,0,0,1,1,0,0,0,1],
    [0,0,1,1,0,0,0,1,0,0,0,1,0,0,0,0], [0,0,0,0,1,0,0,0,1,0,0,0,1,1,0,0],
    [0,1,1,0,0,1,1,0,0,1,1,0,0,1,1,0], [0,0,1,1,0,1,1,0,0,1,1,0,1,1,0,0],
    [0,0,0,1,0,1,1,1,1,1,1,0,1,0,0,0], [0,0,0,0,1,1,1,1,1,1,1,1,0,0,0,0],
    [0,1,1,1,0,0,0,1,1,0,0,0,1,1,1,0], [0,0,1,1,1,0,0,1,1,0,0,1,1,1,0,0],
    [0,1,0,1,0,1,0,1,0,1,0,1,0,1,0,1], [0,0,0,0,1,1,1,1,0,0,0,0,1,1,1,1],
    [0,1,0,1,1,0,1,0,0,1,0,1,1,0,1,0], [0,0,1,1,0,0,1,1,1,1,0,0,1,1,0,0],
    [0,0,1,1,1,1,0,0,0,0,1,1,1,1,0,0], [0,1,0,1,0,1,0,1,1,0,1,0,1,0,1,0],
    [0,1,1,0,1,0,0,1,0,1,1,0,1,0,0,1], [0,1,0,1,1,0,1,0,1,0,1,0,0,1,0,1],
    [0,1,1,1,0,0,1,1,1,1,0,0,1,1,1,0], [0,0,0,1,0,0,1,1,1,1,0,0,1,0,0,0],
    [0,0,1,1,0,0,1,0,0,1,0,0,1,1,0,0], [0,0,1,1,1,0,1,1,1,1,0,1,1,1,0,0],
    [0,1,1,0,1,0,0,1,1,0,0,1,0,1,1,0], [0,0,1,1,1,1,0,0,1,1,0,0,0,0,1,1],
    [0,1,1,0,0,1,1,0,1,0,0,1,1,0,0,1], [0,0,0,0,0,1,1,0,0,1,1,0,0,0,0,0],
    [0,1,0,0,1,1,1,0,0,1,0,0,0,0,0,0], [0,0,1,0,0,1,1,1,0,0,1,0,0,0,0,0],
    [0,0,0,0,0,0,1,0,0,1,1,1,0,0,1,0], [0,0,0,0,0,1,0,0,1,1,1,0,0,1,0,0],
    [0,1,1,0,1,1,0,0,1,0,0,1,0,0,1,1], [0,0,1,1,0,1,1,0,1,1,0,0,1,0,0,1],
    [0,1,1,0,0,0,1,1,1,0,0,1,1,1,0,0], [0,0,1,1,1,0,0,1,1,1,0,0,0,1,1,0],
    [0,1,1,0,1,1,0,0,1,1,0,0,1,0,0,1], [0,1,1,0,0,0,1,1,0,0,1,1,1,0,0,1],
    [0,1,1,1,1,1,1,0,1,0,0,0,0,0,0,1], [0,0,0,1,1,0,0,0,1,1,1,0,0,1,1,1],
    [0,0,0,0,1,1,1,1,0,0,1,1,0,0,1,1], [0,0,1,1,0,0,1,1,1,1,1,1,0,0,0,0],
    [0,0,1,0,0,0,1,0,1,1,1,0,1,1,1,0], [0,1,0,0,0,1,0,0,0,1,1,1,0,1,1,1],
];

const PARTITIONS_3: [[u8; 16]; 64] = [
    [0,0,1,1,0,0,1,1,0,2,2,1,2,2,2,2], [0,0,0,1,0,0,1,1,2,2,1,1,2,2,2,1],
    [0,0,0,0,2,0,0,1,2,2,1,1,2,2,1,1], [0,2,2,2,0,0,2,2,0,0,1,1,0,1,1,1],
    [0,0,0,0,0,0,0,0,1,1,2,2,1,1,2,2], [0,0,1,1,0,0,1,1,0,0,2,2,0,0,2,2],
    [0,0,2,2,0,0,2,2,1,1,1,1,1,1,1,1], [0,0,1,1,0,0,1,1,2,2,1,1,2,2,1,1],
    [0,0,0,0,0,0,0,0,1,1,1,1,2,2,2,2], [0,0,0,0,1,1,1,1,1,1,1,1,2,2,2,2],
    [0,0,0,0,1,1,1,1,2,2,2,2,2,2,2,2], [0,0,1,2,0,0,1,2,0,0,1,2,0,0,1,2],
    [0,1,1,2,0,1,1,2,0,1,1,2,0,1,1,2], [0,1,2,2,0,1,2,2,0,1,2,2,0,1,2,2],
    [0,0,1,1,0,1,1,2,1,1,2,2,1,2,2,2], [0,0,1,1,2,0,0,1,2,2,0,0,2,2,2,0],
    [0,0,0,1,0,0,1,1,0,1,1,2,1,1,2,2], [0,1,1,1,0,0,1,1,2,0,0,1,2,2,0,0],
    [0,0,0,0,1,1,2,2,1,1,2,2,1,1,2,2], [0,0,2,2,0,0,2,2,0,0,2,2,1,1,1,1],
    [0,1,1,1,0,1,1,1,0,2,2,2,0,2,2,2], [0,0,0,1,0,0,0,1,2,2,2,1,2,2,2,1],
    [0,0,0,0,0,0,1,1,0,1,2,2,0,1,2,2], [0,0,0,0,1,1,0,0,2,2,1,0,2,2,1,0],
    [0,1,2,2,0,1,2,2,0,0,1,1,0,0,0,0], [0,0,1,2,0,0,1,2,1,1,2,2,2,2,2,2],
    [0,1,1,0,1,2,2,1,1,2,2,1,0,1,1,0], [0,0,0,0,0,1,1,0,1,2,2,1,1,2,2,1],
    [0,0,2,2,1,1,0,2,1,1,0,2,0,0,2,2], [0,1,1,0,0,1,1,0,2,0,0,2,2,2,2,2],
    [0,0,1,1,0,1,2,2,0,1,2,2,0,0,1,1], [0,0,0,0,2,0,0,0,2,2,1,1,2,2,2,1],
    [0,0,0,0,0,0,0,2,1,1,2,2,1,2,2,2], [0,2,2,2,0,0,2,2,0,0,1,2,0,0,1,1],
    [0,0,1,1,0,0,1,2,0,0,2,2,0,2,2,2], [0,1,2,0,0,1,2,0,0,1,2,0,0,1,2,0],
    [0,0,0,0,1,1,1,1,2,2,2,2,0,0,0,0], [0,1,2,0,1,2,0,1,2,0,1,2,0,1,2,0],
    [0,1,2,0,2,0,1,2,1,2,0,1,0,1,2,0], [0,0,1,1,2,2,0,0,1,1,2,2,0,0,1,1],
    [0,0,1,1,1,1,2,2,2,2,0,0,0,0,1,1], [0,1,0,1,0,1,0,1,2,2,2,2,2,2,2,2],
    [0,0,0,0,0,0,0,0,2,1,2,1,2,1,2,1], [0,0,2,2,1,1,2,2,0,0,2,2,1,1,2,2],
    [0,0,2,2,0,0,1,1,0,0,2,2,0,0,1,1], [0,2,2,0,1,2,2,1,0,2,2,0,1,2,2,1],
    [0,1,0,1,2,2,2,2,2,2,2,2,0,1,0,1], [0,0,0,0,2,1,2,1,2,1,2,1,2,1,2,1],
    [0,1,0,1,0,1,0,1,0,1,0,1,2,2,2,2], [0,2,2,2,0,1,1,1,0,2,2,2,0,1,1,1],
    [0,0,0,2,1,1,1,2,0,0,0,2,1,1,1,2], [0,0,0,0,2,1,1,2,2,1,1,2,2,1,1,2],
    [0,2,2,2,0,1,1,1,0,1,1,1,0,2,2,2], [0,0,0,2,1,1,1,2,1,1,1,2,0,0,0,2],
    [0,1,1,0,0,1,1,0,0,1,1,0,2,2,2,2], [0,0,0,0,0,0,0,0,2,1,1,2,2,1,1,2],
    [0,1,1,0,0,1,1,0,2,2,2,2,2,2,2,2], [0,0,2,2,0,0,1,1,0,0,1,1,0,0,2,2],
    [0,0,2,2,1,1,2,2,1,1,2,2,0,0,2,2], [0,0,0,0,0,0,0,0,0,0,0,0,2,1,1,2],
    [0,0,0,2,0,0,0,1,0,0,0,2,0,0,0,1], [0,2,2,2,1,2,2,2,0,2,2,2,1,2,2,2],
    [0,1,0,1,2,2,2,2,2,2,2,2,2,2,2,2], [0,1,1,1,2,0,1,1,2,2,0,1,2,2,2,0],
];

const ANCHOR_2: [u8; 64] = [
    15,15,15,15,15,15,15,15,15,15,15,15,15,15,15,15,15,2,8,2,2,8,8,15,2,8,2,2,8,8,2,2,
    15,15,6,8,2,8,15,15,2,8,2,2,2,15,15,6,6,2,6,8,15,15,2,2,15,15,15,15,15,2,2,15,
];

const ANCHOR_3_1: [u8; 64] = [
    3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3,
    3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5, 15, 15,
    8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15,
    3, 15, 5, 5, 5, 8, 5, 10, 5, 10, 8, 13, 15, 12, 3, 3,
];

const ANCHOR_3_2: [u8; 64] = [
    15,8,8,3,15,15,3,8,15,15,15,15,15,15,15,8,15,8,15,3,15,8,15,8,3,15,6,10,15,15,10,8,
    15,3,15,10,10,8,9,10,6,15,8,15,3,6,6,8,15,3,15,15,15,15,15,15,15,15,15,15,3,15,15,8,
];

#[inline]
fn expand(v: u8, bits: usize) -> u8 {
    if bits >= 8 { v } else { (v << (8 - bits)) | (v >> (2 * bits - 8)) }
}

#[inline]
fn interp(e0: u8, e1: u8, w: u16) -> u8 {
    ((u16::from(e0) * (64 - w) + u16::from(e1) * w + 32) >> 6) as u8
}

/// Decodes a single 16-byte BC7 block into 16 RGBA8 pixels (row-major 4x4).
#[allow(clippy::needless_range_loop)]
pub(crate) fn decode_bc7_block(block: &[u8; 16]) -> [[u8; 4]; 16] {
    let mode = block[0].trailing_zeros() as usize;
    if mode > 7 {
        return [[0, 0, 0, 0]; 16];
    }
    let mut r = BitReader::new(block);
    r.read(mode + 1);

    // (subsets, partition_bits, rotation_bits, index_sel_bits, color_bits, alpha_bits, ep_pbits, shared_pbits, idx_bits, idx2_bits)
    let (ns, pb, rb, isb, cb, ab, epb, spb, ib, ib2) = match mode {
        0 => (3, 4, 0, 0, 4, 0, true, false, 3, 0),
        1 => (2, 6, 0, 0, 6, 0, false, true, 3, 0),
        2 => (3, 6, 0, 0, 5, 0, false, false, 2, 0),
        3 => (2, 6, 0, 0, 7, 0, true, false, 2, 0),
        4 => (1, 0, 2, 1, 5, 6, false, false, 2, 3),
        5 => (1, 0, 2, 0, 7, 8, false, false, 2, 2),
        6 => (1, 0, 0, 0, 7, 7, true, false, 4, 0),
        7 => (2, 6, 0, 0, 5, 5, true, false, 2, 0),
        _ => unreachable!(),
    };

    let part = if pb > 0 { r.read(pb) as usize } else { 0 };
    let rot = if rb > 0 { r.read(rb) } else { 0 };
    let idx_sel = if isb > 0 { r.read(isb) } else { 0 };

    let mut ep = [[[0u8; 4]; 2]; 3];
    for ch in 0..3 {
        for s in 0..ns {
            for e in 0..2 {
                ep[s][e][ch] = r.read(cb);
            }
        }
    }
    if ab > 0 {
        for s in 0..ns {
            for e in 0..2 {
                ep[s][e][3] = r.read(ab);
            }
        }
    }

    if epb {
        for s in 0..ns {
            for e in 0..2 {
                let p = r.read(1);
                for ch in 0..3 {
                    ep[s][e][ch] = expand((ep[s][e][ch] << 1) | p, cb + 1);
                }
                ep[s][e][3] = if ab > 0 { expand((ep[s][e][3] << 1) | p, ab + 1) } else { 0xFF };
            }
        }
    } else if spb {
        for s in 0..ns {
            let p = r.read(1);
            for e in 0..2 {
                for ch in 0..3 {
                    ep[s][e][ch] = expand((ep[s][e][ch] << 1) | p, cb + 1);
                }
                ep[s][e][3] = 0xFF;
            }
        }
    } else {
        for s in 0..ns {
            for e in 0..2 {
                for ch in 0..3 {
                    ep[s][e][ch] = expand(ep[s][e][ch], cb);
                }
                ep[s][e][3] = if ab > 0 { expand(ep[s][e][3], ab) } else { 0xFF };
            }
        }
    }

    let mut idx = [0u8; 16];
    for i in 0..16 {
        let is_anchor = match ns {
            1 => i == 0,
            2 => i == 0 || i == ANCHOR_2[part] as usize,
            3 => i == 0 || i == ANCHOR_3_1[part] as usize || i == ANCHOR_3_2[part] as usize,
            _ => false,
        };
        idx[i] = r.read(if is_anchor { ib - 1 } else { ib });
    }
    let mut idx2 = [0u8; 16];
    if ib2 > 0 {
        for i in 0..16 {
            idx2[i] = r.read(if i == 0 { ib2 - 1 } else { ib2 });
        }
    }

    let weight = |w_bits: usize, v: u8| -> u16 {
        match w_bits {
            2 => WEIGHTS2[v as usize],
            3 => WEIGHTS3[v as usize],
            4 => WEIGHTS4[v as usize],
            _ => 0,
        }
    };

    let mut out = [[0u8; 4]; 16];
    for i in 0..16 {
        let subset = match ns {
            1 => 0,
            2 => PARTITIONS_2[part][i] as usize,
            3 => PARTITIONS_3[part][i] as usize,
            _ => 0,
        };
        let (cw, aw) = if ib2 > 0 {
            if idx_sel == 0 {
                (weight(ib, idx[i]), weight(ib2, idx2[i]))
            } else {
                (weight(ib2, idx2[i]), weight(ib, idx[i]))
            }
        } else {
            let w = weight(ib, idx[i]);
            (w, w)
        };
        let mut p = [
            interp(ep[subset][0][0], ep[subset][1][0], cw),
            interp(ep[subset][0][1], ep[subset][1][1], cw),
            interp(ep[subset][0][2], ep[subset][1][2], cw),
            interp(ep[subset][0][3], ep[subset][1][3], aw),
        ];
        match rot {
            1 => p.swap(0, 3),
            2 => p.swap(1, 3),
            3 => p.swap(2, 3),
            _ => {}
        }
        out[i] = p;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_transparent_and_opaque_bc7_mode5_blocks() {
        let transparent: [u8; 16] = [0x20, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x03, 0x00, 0xAC, 0xAA, 0xAA, 0xAA, 0x00, 0x00, 0x00, 0x00];
        let px = decode_bc7_block(&transparent);
        assert!(px.iter().all(|p| p[3] == 0));

        // Mode 5, all RGB=0x7F (expanded 0xFF), A0=0xFF, A1=0xFF.
        let white: [u8; 16] = [0x20, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        let px = decode_bc7_block(&white);
        assert!(px.iter().all(|&p| p == [0xFF, 0xFF, 0xFF, 0xFF]));
    }

    #[test]
    fn sw64s_offsets_are_unique_across_a_64x64_tile() {
        let mut seen = std::collections::HashSet::new();
        for y in 0..64 {
            for x in 0..64 {
                assert!(seen.insert(sw64s_offset(x, y)), "duplicate at ({x},{y})");
            }
        }
        assert_eq!(seen.len(), 4096);
    }

    #[test]
    fn bc7_anchor_tables_match_partition_subsets() {
        for p in 0..64 {
            assert_ne!(ANCHOR_2[p], 0);
            assert_eq!(PARTITIONS_2[p][ANCHOR_2[p] as usize], 1);
            assert_ne!(ANCHOR_3_1[p], 0);
            assert_ne!(ANCHOR_3_2[p], 0);
            assert_ne!(ANCHOR_3_1[p], ANCHOR_3_2[p]);
            assert_eq!(PARTITIONS_3[p][ANCHOR_3_1[p] as usize], 1);
            assert_eq!(PARTITIONS_3[p][ANCHOR_3_2[p] as usize], 2);
        }
    }

    #[test]
    fn bc7_decoder_handles_all_modes_and_partitions_without_overreading() {
        assert_eq!(decode_bc7_block(&[0u8; 16]), [[0, 0, 0, 0]; 16]);
        for mode in 0u8..8 {
            for part in 0u8..64 {
                let mut block = [0u8; 16];
                let header = u16::from(1u8 << mode) | (u16::from(part) << (mode + 1));
                block[0] = header as u8;
                block[1] = (header >> 8) as u8;
                let _ = decode_bc7_block(&block);
            }
        }
    }
}
