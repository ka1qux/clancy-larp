//! Recording a picture's rays into a list of ours: what the programs of `shaders/pt` are given, and for how long it is kept.
use std::sync::Mutex;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::super::passes::{self, Is, Seen, turn};
use super::super::recorder::Renderer;
use super::super::space::Space;
use super::super::views::{Mapped, TITLE, Views, lines};
use super::super::{hooks, rays};
use super::camera::{self, Lens};
use super::found::{self, Bytes, Found};
use super::{Hits, KeyLight, Light, Scene, held};
use crate::d3d::err;

type List = ID3D12GraphicsCommandList7;

// ---- What the programs are told ------------------------------------------------------------------------------------------------------------

/// The words of `PtFrame` (`shaders/pt/pt_common.hlsli`).
pub(super) const WORDS: usize = 45;
pub(super) type Words = [u32; WORDS];

const INVERTED: u32 = 1;
const FAR: u32 = 2;
const CACHE: u32 = 4;
const CORNERS: [u32; 2] = [8, 16];
/// What the sun's program was given of the title's (`sun_bias_bound`), and that the clouds are to be in its mask: without them it keeps the title's.
const BIAS: [u32; 2] = [1, 2];
const CLOUDS: u32 = 8;
const CLOUDS_WANTED: u32 = 16;

/// How wide the sun is (degrees), and how many rays a pixel has for it and for the indirect light.
const SUN_RADIUS: f32 = 0.27;
const RAYS: u32 = 2;
/// How far contact shadows reach (metres) and how strong they are; how strong the bounced light is, how much of it a surface gives back, and how far it
/// comes from; and how rough a surface is at the most whose mirrored rays are traced.
const CONTACT: [f32; 2] = [1.75, 0.42];
const BOUNCED: f32 = 0.75;
const GIVEN_BACK: f32 = 0.3;
const BOUNCED_FROM: f32 = 8.0;
const GLOSSY: f32 = 0.25;
/// So much of what is near the eye goes over into the title's own light, at its edge.
const FADES: f32 = 2.0 / 15.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lane {
    Indirect,
    Sun,
    Guide,
}

impl Lane {
    pub(super) fn of(l: &Light) -> Lane {
        if l.sun { Lane::Sun } else { Lane::Indirect }
    }

    pub(super) fn format(self) -> DXGI_FORMAT {
        match self {
            Lane::Indirect => DXGI_FORMAT_R16G16B16A16_FLOAT,
            Lane::Sun => DXGI_FORMAT_R8_UNORM,
            Lane::Guide => DXGI_FORMAT_R16_FLOAT,
        }
    }

    fn program(self) -> (usize, &'static [u8]) {
        match self {
            Lane::Indirect => (0, include_bytes!("../../../shaders/pt/pt_bounce.dxil")),
            Lane::Sun => (1, include_bytes!("../../../shaders/pt/pt_sun.dxil")),
            Lane::Guide => (2, include_bytes!("../../../shaders/pt/pt_guide.dxil")),
        }
    }
}

/// A picture to trace.
#[derive(Clone, Copy, Debug)]
pub(super) struct Work {
    pub(super) lane: Lane,
    pub(super) lens: Lens,
    pub(super) size: [u32; 2],
    pub(super) index: u32,
    pub(super) key: Option<KeyLight>,
    pub(super) hits: Option<Hits>,
    pub(super) exposure: Option<Bytes>,
    pub(super) found: Found,
}

impl Work {
    /// The words that do not depend on what of the title's was found.
    pub(super) fn words(&self, near: f32) -> Words {
        let mut words = [0; WORDS];
        let mut put = |at: usize, values: &[f32]| words[at..].iter_mut().zip(values).for_each(|(w, v)| *w = v.to_bits());
        for (i, (ray, depth)) in self.lens.rays.iter().zip(self.lens.depth).enumerate() {
            put(4 * i, ray);
            put(4 * i + 3, &[depth]);
        }
        put(12, &self.lens.texel);
        put(14, &self.lens.jitter);
        put(16, &self.key.map_or([0.0; 3], |k| k.direction));
        put(19, &[camera::cap(SUN_RADIUS)]);
        put(25, &[CONTACT[0], CONTACT[1], BOUNCED, GLOSSY, GIVEN_BACK, BOUNCED_FROM]);
        put(34, &[near * (1.0 - FADES), near]);
        let flags = FAR | if self.lens.inverted { INVERTED } else { 0 };
        words[20..25].copy_from_slice(&[self.size[0], self.size[1], self.index, flags, RAYS]);
        words
    }
}

// ---- The structures ------------------------------------------------------------------------------------------------------------------------

/// The two structures as they were when they were asked for: where the card has them, and what was built there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Roots {
    at: [u64; 2],
    sums: [u64; 2],
    near: f32,
}

impl Roots {
    pub(super) fn of(r: &Renderer, s: &Scene) -> Result<Roots, String> {
        let mut roots = Roots { at: [0; 2], sums: [0; 2], near: s.near };
        for (i, (&handle, &root)) in s.handles.iter().zip(&s.roots).enumerate() {
            if hooks::structure(handle) != Some(root) {
                return Err("a view of its structures is of another".into());
            }
            (roots.at[i], roots.sums[i]) = Roots::found(r, root)?;
        }
        Ok(roots)
    }

    /// The card's address of a structure of ours, and what was built there. (A view has that address, or one of the title's.)
    fn found(r: &Renderer, root: u64) -> Result<(u64, u64), String> {
        let at = if r.rays.holds(root) { root } else { r.space.va(r.space.title_address(root)) };
        let built = r.rays.at(at).and_then(|(_, built)| built).ok_or("a structure of its was not built by ours")?;
        Ok((at, built.sum))
    }

    /// They are still what they were.
    fn stand(&self, r: &Renderer) -> bool {
        (0..2).all(|i| matches!(r.rays.at(self.at[i]), Some((_, Some(b))) if b.sum == self.sums[i]))
    }
}

// ---- Textures ------------------------------------------------------------------------------------------------------------------------------

pub(super) fn fits(texture: &ID3D12Resource, size: [u32; 2]) -> bool {
    // SAFETY: a plain question.
    let d = unsafe { texture.GetDesc() };
    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.Width == size[0].into() && d.Height == size[1] && d.SampleDesc.Count == 1 && d.DepthOrArraySize == 1
}

/// A program can write it in this format.
pub(super) fn is_written(texture: &ID3D12Resource, format: DXGI_FORMAT) -> bool {
    // SAFETY: a plain question.
    let d = unsafe { texture.GetDesc() };
    d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) && passes::plain(d.Format) == format
}

/// A picture of indirect light, to be copied to where no program can write. One of another size goes once the card is through with it.
pub(super) fn scratch(device: &ID3D12Device, size: [u32; 2]) -> Result<ID3D12Resource, String> {
    static KEPT: Mutex<Vec<(Instant, [u32; 2], ID3D12Resource)>> = Mutex::new(Vec::new());
    let mut kept = held(&KEPT);
    kept.retain(|(since, of, _)| *of == size || hooks::may_need(*since));
    let at = match kept.iter().position(|k| k.1 == size) {
        Some(at) => at,
        None => {
            kept.push((Instant::now(), size, passes::texture(device, size, Lane::Indirect.format())?));
            kept.len() - 1
        }
    };
    kept[at].0 = Instant::now();
    Ok(kept[at].2.clone())
}

// ---- What is kept --------------------------------------------------------------------------------------------------------------------------

struct Program {
    signature: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}

/// A program whose root signature is its own. (Three of them are made by the title's thread, at the first frame that is traced.)
pub(super) fn made(device: &ID3D12Device, code: &[u8]) -> Result<(ID3D12RootSignature, ID3D12PipelineState), String> {
    // SAFETY: programs of our own.
    unsafe {
        let signature: ID3D12RootSignature = device.CreateRootSignature(0, code).map_err(err("the root signature of traced light"))?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }, ..Default::default() };
        let pipeline = device.CreateComputePipelineState(&desc).map_err(err("a program of traced light"))?;
        Ok((signature, pipeline))
    }
}

/// What the card reads for one picture, until it is through with it.
struct Flight {
    lane: Lane,
    words: Mapped,
    /// The sun's: the lines of the title's places, and how often each page of them had changed when it was copied.
    lines: Option<(Mapped, Vec<u32>)>,
    /// The picture, if its own texture cannot be written.
    scratch: Option<([u32; 2], ID3D12Resource)>,
    since: Option<Instant>,
}

#[derive(Default)]
struct Pool {
    flights: Vec<Flight>,
    programs: [Option<Program>; 3],
    lines: lines::Lines,
}

static POOL: Mutex<Option<Pool>> = Mutex::new(None);

/// So many pictures wait for the card at the most.
const MOST: usize = 24;

/// A frame is over: what the card is through with may be used again, and goes once nothing is traced any more.
pub(super) fn retire(r: &Renderer, on: bool) {
    let mut held = held(&POOL);
    let Some(pool) = held.as_mut() else { return };
    for f in &mut pool.flights {
        if f.since.is_some_and(|when| r.lists.through(when)) {
            f.since = None;
        }
    }
    if !on {
        pool.flights.retain(|f| f.since.is_some());
        if pool.flights.is_empty() {
            *held = None;
        }
    }
}

impl Flight {
    fn new(device: &ID3D12Device, lane: Lane) -> Result<Flight, String> {
        Ok(Flight { lane, words: Mapped::new(device, 256)?, lines: None, scratch: None, since: None })
    }

    /// Brings its copy of the lines up to date: where the card has it.
    fn lines(&mut self, device: &ID3D12Device, now: &lines::Lines) -> Result<u64, String> {
        let all = now.all();
        if self.lines.as_ref().is_none_or(|(_, pages)| pages.len() != now.pages.len()) {
            self.lines = Some((Mapped::new(device, size_of_val(all) as u64)?, vec![0; now.pages.len()]));
        }
        let (to, pages) = self.lines.as_mut().ok_or("no memory")?;
        for (n, ((page, had), now)) in all.chunks(lines::PAGE).zip(pages).zip(&now.pages).enumerate() {
            if *had != *now {
                // SAFETY: as long as all of them; the card is through with what it read of it.
                unsafe { std::ptr::copy_nonoverlapping(page.as_ptr(), (to.cpu as *mut lines::Line).add(n * lines::PAGE), page.len()) };
                *had = *now;
            }
        }
        Ok(to.va)
    }
}

// ---- Recording -----------------------------------------------------------------------------------------------------------------------------

/// Memory of the title's as the card has it, if all of it is there in one piece.
fn on_card(r: &Renderer, (at, bytes): Bytes) -> Option<u64> {
    let at = r.space.title_address(at);
    if bytes == 0 || !Space::holds(at, bytes) || !r.space.backed(at, bytes) || r.space.run(at, bytes) != bytes {
        return None;
    }
    Some(r.space.va(at)).filter(|va| *va != 0 && va % 4 == 0)
}

/// What the sun's program is given by address, in the order of its root signature.
fn sun(r: &Renderer, pool: &mut Pool, flight: &mut Flight, work: &Work, first: u64, words: &mut Words) -> Result<[u64; 8], String> {
    // (Something has to be there, and a program that is told nothing of it reads none of it.)
    let mut at = [flight.words.va; 8];
    // SAFETY: where the title has its records.
    unsafe { r.views.look(first, &mut pool.lines) };
    if let Some(h) = work.hits
        && let Some(records) = on_card(r, (h.address, h.bytes))
    {
        at[0] = records;
        at[1] = flight.lines(&r.device, &pool.lines)?;
        (words[36], words[37]) = (h.count, pool.lines.all().len() as u32);
    }
    for (i, (bytes, least)) in work.found.bytes.into_iter().zip([212, 312, 68, 32]).enumerate() {
        if bytes.1 >= least
            && let Some(there) = on_card(r, bytes)
        {
            at[2 + i] = there;
            if i < 2 { words[38] |= BIAS[i] } else { words[40 + i] = bytes.1.min(u32::MAX.into()) as u32 }
        }
    }
    let lines = pool.lines.all();
    let picture = |place: u32| if place != 0 && lines.get(place as usize).is_some_and(|l| l.is(lines::PICTURE, 0)) { place } else { 0 };
    for (i, place) in work.found.pictures.into_iter().enumerate() {
        words[39 + i] = picture(place);
    }
    words[38] |= CLOUDS_WANTED;
    if let Some(c) = work.found.clouds
        && picture(c.picture) != 0
        && let [Some(a), Some(b)] = [0, 1].map(|i| on_card(r, (c.bytes[i].0, found::CLOUDS[i])))
    {
        (at[6], at[7]) = (a, b);
        words[38] |= CLOUDS;
        words[44] = c.picture;
    }
    Ok(at)
}

/// The views of the title's cache of light, and of the exposure: each in the title's own place, or one of nothing in ours.
fn cache(r: &Renderer, work: &Work, first: u64, spare: u32, words: &mut Words) -> [D3D12_GPU_DESCRIPTOR_HANDLE; 5] {
    let exposure = work.exposure.and_then(|(record, bytes)| {
        let place = record.wrapping_sub(first) / 32;
        (place < TITLE.into()).then(|| (r.views.of(place as u32), bytes as u32))
    });
    let [constants, table, light, depth] = work.found.cache;
    let asked = [
        (constants, lines::BYTES, 1844),
        (table, lines::NUMBERS, 4),
        (light, lines::BYTES, 56),
        (depth, lines::PICTURE, 0),
        (exposure.map_or(0, |e| e.0), lines::BYTES, exposure.map_or(0, |e| e.1.max(12))),
    ];
    let mut all = true;
    let views = std::array::from_fn(|i| {
        let (place, kind, least) = asked[i];
        // SAFETY: where the title has its records.
        let line = unsafe { r.views.place_line(first, place) };
        if place != 0 && line.is(kind, least) {
            if let Some(word) = [Some(32), None, Some(33), None, Some(31)][i] {
                words[word] = line.shift;
            }
            return r.views.card(place);
        }
        all = false;
        r.views.shows_nothing(spare + i as u32, kind);
        r.views.card(spare + i as u32)
    });
    if all {
        words[23] |= CACHE;
    } else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("path tracing: the title's cache of light was not found for a frame; that one has contact shadows alone"));
    }
    views
}

/// Traces a picture. `reads`: depth, the surfaces, and the title's own picture; they and `out` are at home, before and behind it. On an error nothing was
/// recorded.
pub(super) fn record(r: &Renderer, list: &List, work: &Work, roots: &Roots, reads: [Seen<'_>; 3], out: &ID3D12Resource) -> Result<(), String> {
    let format = work.lane.format();
    if !fits(out, work.size) || reads.iter().any(|(t, _)| !fits(t, work.size)) {
        return Err("a picture has another size".into());
    }
    if !roots.stand(r) {
        return Err("a structure was built anew meanwhile".into());
    }
    let mut guard = held(&POOL);
    let pool = guard.get_or_insert_default();
    let device = &r.device;
    let (n, code) = work.lane.program();
    if pool.programs[n].is_none() {
        let (signature, pipeline) = made(device, code)?;
        pool.programs[n] = Some(Program { signature, pipeline });
    }
    let mut flight = match pool.flights.iter().position(|f| f.since.is_none() && f.lane == work.lane) {
        Some(i) => pool.flights.swap_remove(i),
        None if pool.flights.len() >= MOST => return Err("the card is too far behind".into()),
        None => Flight::new(device, work.lane)?,
    };
    // SAFETY: a variable of the title's, which it sets before its first view.
    let first = unsafe { crate::title::get::<u64>(r.engine.views) };
    let ring = Views::ring_slot(r.views.blocks.take(), 0);
    let mut words = work.words(roots.near);
    let (mut given, mut tables, mut corners) = ([0; 8], [D3D12_GPU_DESCRIPTOR_HANDLE::default(); 5], [r.rays.pool(); 3]);
    match work.lane {
        Lane::Sun => given = sun(r, pool, &mut flight, work, first, &mut words)?,
        Lane::Indirect => {
            tables = cache(r, work, first, ring + 4, &mut words);
            for i in 0..2 {
                if let Some(beside) = r.rays.beside(roots.at[i]) {
                    corners[1 + i] += beside;
                    words[23] |= CORNERS[i];
                }
            }
        }
        Lane::Guide => {}
    }
    // (A guide is read and written at once.)
    let in_place = is_written(out, format) && !reads.iter().any(|(t, _)| *t == out);
    if !in_place && flight.scratch.as_ref().is_none_or(|s| s.0 != work.size) {
        flight.scratch = Some((work.size, passes::texture(device, work.size, format)?));
    }
    let program = pool.programs[n].as_ref().ok_or("no program")?;
    let to = if in_place { out } else { flight.scratch.as_ref().map(|s| &s.1).ok_or("no texture")? };
    // SAFETY: an open list of ours; views in a block of the ring nobody else has; whatever is named stays until the card is through with it.
    unsafe {
        std::ptr::copy_nonoverlapping(words.as_ptr(), flight.words.cpu as *mut u32, WORDS);
        for (i, (texture, format)) in (0..).zip(reads) {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
            };
            device.CreateShaderResourceView(texture, Some(&desc), r.views.place_of(ring + i));
        }
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: format, ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D, ..Default::default() };
        device.CreateUnorderedAccessView(to, None::<&ID3D12Resource>, Some(&desc), r.views.place_of(ring + 3));

        list.SetDescriptorHeaps(&r.views.heaps());
        rays::barrier(list);
        reads.iter().for_each(|(t, _)| turn(list, t, Is::Home, Is::Read));
        turn(list, to, Is::Home, Is::Written);
        list.SetComputeRootSignature(&program.signature);
        list.SetPipelineState(&program.pipeline);
        list.SetComputeRootConstantBufferView(0, flight.words.va);
        (1..).zip(roots.at).for_each(|(n, at)| list.SetComputeRootShaderResourceView(n, at));
        (3..).zip(0..4).for_each(|(n, i)| list.SetComputeRootDescriptorTable(n, r.views.card(ring + i)));
        match work.lane {
            Lane::Sun => (7..).zip(given).for_each(|(n, at)| list.SetComputeRootShaderResourceView(n, at)),
            Lane::Indirect => {
                (7..).zip(corners).for_each(|(n, at)| list.SetComputeRootUnorderedAccessView(n, at));
                (10..).zip(tables).for_each(|(n, view)| list.SetComputeRootDescriptorTable(n, view));
            }
            Lane::Guide => {}
        }
        list.Dispatch(work.size[0].div_ceil(8), work.size[1].div_ceil(8), 1);
        turn(list, to, Is::Written, Is::Home);
        reads.iter().for_each(|(t, _)| turn(list, t, Is::Read, Is::Home));
        if to != out {
            list.CopyResource(out, to);
            // (Whoever reads it next waits for the copy.)
            turn(list, out, Is::Home, Is::Home);
        }
    }
    flight.since = Some(Instant::now());
    pool.flights.push(flight);
    Ok(())
}

/// For the test with structures (`traced_tests.rs`): what of the title's a picture is traced with.
#[cfg(test)]
pub(in crate::render) struct Trial {
    pub(in crate::render) tops: [u64; 2],
    pub(in crate::render) camera: super::Camera,
    pub(in crate::render) size: [u32; 2],
    pub(in crate::render) to_sun: [f32; 3],
    pub(in crate::render) hits: Option<(u64, u32)>,
    /// The record of its view, and its bytes.
    pub(in crate::render) exposure: Option<Bytes>,
    pub(in crate::render) cache: [u32; 4],
    /// The clouds' constants, and the place of their picture.
    pub(in crate::render) clouds: Option<([u64; 2], u32)>,
}

#[cfg(test)]
impl Trial {
    pub(in crate::render) fn trace(&self, r: &Renderer, list: &List, lane: usize, reads: [Seen<'_>; 3], out: &ID3D12Resource) -> Result<(), String> {
        let lane = [Lane::Indirect, Lane::Sun, Lane::Guide][lane];
        let [a, b] = [Roots::found(r, self.tops[0])?, Roots::found(r, self.tops[1])?];
        let roots = Roots { at: [a.0, b.0], sums: [a.1, b.1], near: 10.0 };
        let clouds = self.clouds.map(|(at, picture)| found::Clouds { bytes: [(at[0], found::CLOUDS[0]), (at[1], found::CLOUDS[1])], picture });
        let work = Work {
            lane,
            lens: self.camera.lens(self.size, [0.0; 2]).ok_or("no camera")?,
            size: self.size,
            index: 5,
            key: Some(KeyLight { direction: self.to_sun, radiance: [1.0; 3], is_sun: true }),
            hits: self.hits.map(|(address, count)| Hits { address, bytes: 116 * u64::from(count), count }),
            exposure: self.exposure,
            found: Found { clouds, cache: self.cache, ..Found::default() },
        };
        record(r, list, &work, &roots, reads, out)
    }
}
