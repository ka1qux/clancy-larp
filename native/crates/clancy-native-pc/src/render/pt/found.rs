//! What the title's own programs for light read, by the tables of their dispatches: how far rays keep from a surface, the textures a surface's height
//! comes from, the clouds over the sun, and the cache of indirect light. [`super`] gives it to ours.
use std::sync::{Arc, Mutex};

use super::super::engine::Pipe;
use super::super::frames;
use super::super::recorder::{Recorder, Renderer};
use super::super::records::Says;
use super::super::textures::Tex;
use super::held;

/// Reads the cache of indirect light for what a ray struck.
const CACHE: u64 = 0xb957ea3d24638c72;
/// The shadow maps laid over the picture in tiles: they have the clouds in every frame.
const TILED: [u64; 6] = [0x191ecaed66eea3b1, 0x65de113e23fa4fdd, 0x804b342cb4b9d1e9, 0x922e1d0ee1e19a85, 0xab5455fc6abb804f, 0xbe6ce5d849d51127];
/// The sun's traced shadows whose constants of the clouds are entry 13 of the second table, entry 15, and those without clouds.
const SUN_13: [u64; 10] = [
    0x43ce3255529b200a,
    0x881646f629ed5b13,
    0x9701445db7a7e2f9,
    0x9ad3577822ed8af2,
    0xa96bb7e19625fc8d,
    0xb1e1f8b58b12a8bb,
    0xc2d3fdeffa839418,
    0xd50c03da6d935d87,
    0xe9c39e7efe3c508d,
    0xf656e96a62bb116b,
];
const SUN_15: [u64; 10] = [
    0x1250dc0656b3c091,
    0x221925bf9ed4e06e,
    0x22f3f0f74693bff9,
    0x534b3645dd344ab2,
    0x693d1d787d4a22eb,
    0x7ec122fc9eedf367,
    0x813783478ebb80e6,
    0xa41f0b553a07e79d,
    0xfb515ca95d694c18,
    0xffd9788ba9fec033,
];
const SUN_CLEAR: [u64; 8] =
    [0x17829ac71aab4e8d, 0xa0544eac81df1fc8, 0xa1b20bc47e3c9597, 0xafeea48bbb9913ad, 0xba263b6ab4b6d619, 0xd4c32d1ea3b676be, 0xe8c962358d862e3f, 0xff6a098566877642];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Program {
    Cache,
    Tiled,
    Sun { clouds: Option<u32> },
}

pub(super) fn program(hash: u64) -> Option<Program> {
    let has = |all: &[u64]| all.binary_search(&hash).is_ok();
    Some(match hash {
        CACHE => Program::Cache,
        _ if has(&TILED) => Program::Tiled,
        _ if has(&SUN_13) => Program::Sun { clouds: Some(13) },
        _ if has(&SUN_15) => Program::Sun { clouds: Some(15) },
        _ if has(&SUN_CLEAR) => Program::Sun { clouds: None },
        _ => return None,
    })
}

/// Some of the title's memory: where, and how much.
pub(super) type Bytes = (u64, u64);

/// The bytes the clouds' constants and where they stand have at least.
pub(super) const CLOUDS: [u64; 2] = [588, 576];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Clouds {
    pub(super) bytes: [Bytes; 2],
    /// The place of their picture.
    pub(super) picture: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    /// What the sun's programs read by address: how far rays keep from a surface, how high its relief is, the instances' records, and projections.
    pub(super) bytes: [Bytes; 4],
    /// Places: depth without relief, the relief's heights, and kinds of surfaces.
    pub(super) pictures: [u32; 3],
    pub(super) clouds: Option<Clouds>,
    /// Places: the cache's constants, its table, its light from all sides, and how far its probes see.
    pub(super) cache: [u32; 4],
}

#[derive(Default)]
struct All {
    /// By the depth texture, with the frame.
    suns: [Option<(u32, u64, Found)>; 2],
    clouds: Option<(u64, Clouds)>,
    cache: Option<(u64, [u32; 4])>,
}

static ALL: Mutex<All> = Mutex::new(All { suns: [None; 2], clouds: None, cache: None });

pub(super) fn forget() {
    *held(&ALL) = All::default();
}

/// A dispatch was recorded, in a frame that is traced.
///
/// # Safety
/// As [`Recorder::says`].
pub(in crate::render) unsafe fn tell(rec: &mut Recorder, pipe: Pipe) {
    let Some(program) = rec.hashes()[0].and_then(program) else { return };
    // SAFETY: the caller's, for all of them.
    let place = |rec: &mut Recorder, entry| unsafe { rec.place_said(pipe, 0, entry) }.unwrap_or(0);
    let now = frames::now();
    if program == Program::Cache {
        let cache = [20, 22, 8, 65].map(|entry| place(rec, entry));
        held(&ALL).cache = Some((now, cache));
        return;
    }
    let clouds = |rec: &mut Recorder, entry| {
        // SAFETY: as above.
        let bytes = unsafe { [rec.bytes_said(pipe, 0, 9)?, rec.bytes_said(pipe, 1, entry)?] };
        let c = Clouds { bytes, picture: place(rec, 39) };
        (c.picture != 0 && (0..2).all(|i| bytes[i].1 >= CLOUDS[i])).then_some(c)
    };
    let sky = match program {
        Program::Tiled => {
            if let Some(c) = clouds(rec, 7) {
                held(&ALL).clouds = Some((now, c));
            }
            return;
        }
        Program::Sun { clouds: Some(entry) } => clouds(rec, entry),
        _ => None,
    };
    // SAFETY: as above.
    let (depth, bytes) = unsafe { (rec.says(pipe, 0, 37), [70, 10, 1, 21].map(|entry| rec.bytes_said(pipe, 0, entry).unwrap_or_default())) };
    let Some(Says::Shader { resource, .. }) = depth else { return };
    let Some(depth) = rec.shared().textures.get(resource.object) else { return };
    let pictures = [45, 43, 25].map(|entry| place(rec, entry));
    let mut all = held(&ALL);
    // (Its own place, else that of the older one.)
    let at = all.suns.iter().position(|s| s.is_some_and(|s| s.0 == depth.id)).unwrap_or_else(|| usize::from(all.suns[1].map(|s| s.1) < all.suns[0].map(|s| s.1)));
    let before = all.suns[at].filter(|s| s.0 == depth.id && now.abs_diff(s.1) <= 1).and_then(|s| s.2.clouds);
    all.suns[at] = Some((depth.id, now, Found { bytes, pictures, clouds: sky.or(before), cache: [0; 4] }));
}

/// What was found for the picture with this depth. The textures of ours that are read by it go into `used`; one that is in there already is not given out.
pub(super) fn for_depth(r: &Renderer, depth: u32, used: &mut Vec<Arc<Tex>>) -> Found {
    let now = frames::now();
    let mut f = {
        let all = held(&ALL);
        let mut f = all.suns.iter().flatten().find(|s| s.0 == depth && now.abs_diff(s.1) <= 1).map(|s| s.2).unwrap_or_default();
        f.clouds = f.clouds.or(all.clouds.filter(|c| now.abs_diff(c.0) <= 2).map(|c| c.1));
        f.cache = all.cache.filter(|c| now.abs_diff(c.0) <= 4).map_or([0; 4], |c| c.1);
        f
    };
    let own = used.len();
    let clouds = f.clouds.as_mut().map(|c| &mut c.picture);
    for place in f.pictures.iter_mut().chain(clouds).chain([&mut f.cache[3]]).filter(|p| **p != 0) {
        match r.views.picture_in(*place) {
            None => *place = 0,
            Some(Some(t)) if used[..own].iter().any(|u| u.id == t.id) => *place = 0,
            Some(Some(t)) if !used.iter().any(|u| u.id == t.id) => used.push(t),
            Some(_) => {}
        }
    }
    f
}

/// Each row of numbers goes up: it is looked up by halves.
#[cfg(test)]
pub(super) fn rows_are_in_order() -> bool {
    [TILED.as_slice(), &SUN_13, &SUN_15, &SUN_CLEAR].iter().all(|row| row.is_sorted())
}
