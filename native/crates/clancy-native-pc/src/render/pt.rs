//! Path tracing: the sun's shadows, the contact shadows and one bounce of the indirect light, traced on the card in place of the title's own pictures of
//! them, and the holes in what Ray Reconstruction is told of mirrored rays (`docs/PC_RENDER.md`, "Path tracing").
//!
//! [`crate::engine::path_tracing`] has the title light with two targets of ours and calls [`light`] to fill them. What the programs need besides is the
//! title's own: its structures for rays ([`super::rays`]), what it says of their geometries ([`super::views`]' lines), its cache of light, its exposure and
//! its clouds, found in the tables of its own dispatches ([`found`]).
//!
//! The picture is full of noise before Ray Reconstruction, so light is only traced while that makes the pictures ([`begins`]). With the option off nothing
//! of the title is changed, nothing is made, and recorders ask one word ([`is_on`]).
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::passes::{Is, Pass, turn};
use super::recorder::{Recorder, Renderer};
use super::records::Says;
use super::resources::{self, What};
use super::textures::Tex;
use super::{frames, hooks, rr};

mod camera;
mod found;
mod record;
#[cfg(test)]
mod tests;

pub(crate) use camera::Camera;
pub(super) use found::tell;
#[cfg(test)]
pub(super) use record::Trial;

// ---- Whether -----------------------------------------------------------------------------------------------------------------------------

static ASKED: AtomicBool = AtomicBool::new(false);
/// The title's calls go through ours, from this start on.
static THERE: AtomicBool = AtomicBool::new(false);
/// The frames are traced.
static ON: AtomicBool = AtomicBool::new(false);
/// Counts how often [`ON`] changed.
static EPOCH: AtomicU64 = AtomicU64::new(1);
/// Why it is not there though it was asked for at the start.
static NOT: Mutex<Option<String>> = Mutex::new(None);

fn held<T>(lock: &'static Mutex<T>) -> MutexGuard<'static, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

/// The player wants it, or not.
pub(crate) fn ask(on: bool) {
    if ASKED.swap(on, Relaxed) != on {
        tracing::info!("path tracing: {}", if on { "wanted" } else { "off" });
    }
}

/// For tests on a card without Ray Reconstruction: the light is traced, and nothing takes the noise out of it (`CLANCY_PATH_TRACING_NOISY=1`).
fn noisy() -> bool {
    static NOISY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NOISY.get_or_init(|| std::env::var("CLANCY_PATH_TRACING_NOISY").is_ok_and(|v| v.trim() == "1"))
}

/// Whether this card can, or why not.
fn able(device: &ID3D12Device) -> Result<(), String> {
    let mut rays = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    let mut model = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_6 };
    // SAFETY: plain questions, each with the structure it is answered in.
    let (rays_said, model_said) = unsafe {
        (
            device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, (&raw mut rays).cast(), size_of_val(&rays) as u32),
            device.CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, (&raw mut model).cast(), size_of_val(&model) as u32),
        )
    };
    if rays_said.is_err() || rays.RaytracingTier.0 < D3D12_RAYTRACING_TIER_1_1.0 {
        return Err("this card or its driver cannot trace rays from any program (DXR 1.1)".into());
    }
    if model_said.is_err() || model.HighestShaderModel.0 < D3D_SHADER_MODEL_6_6.0 {
        return Err("this card or its driver has no shader model 6.6".into());
    }
    Ok(())
}

/// Before the title runs: has it light with ours, if the player wants that and this PC can. An error: the title is left half changed and must not start.
///
/// # Safety
/// As [`crate::engine::path_tracing::install`].
pub(super) unsafe fn install(base: usize, device: &ID3D12Device, rays: bool) -> Result<(), String> {
    if !ASKED.load(Relaxed) {
        return Ok(());
    }
    let can = if !rays {
        Err("ray tracing is off".into())
    } else if noisy() {
        able(device)
    } else {
        rr::there().map_err(|why| format!("it needs DLSS Ray Reconstruction, so an NVIDIA RTX card: {why}")).and_then(|()| able(device))
    };
    // SAFETY: the caller's.
    let went = match can {
        Ok(()) => unsafe { crate::engine::path_tracing::install(base) }?,
        Err(why) => Err(why),
    };
    match went {
        Ok(()) => {
            THERE.store(true, Relaxed);
            tracing::info!("path tracing: the title's light goes through ours{}", if noisy() { "; for tests, without Ray Reconstruction" } else { "" });
        }
        Err(why) => {
            tracing::warn!("path tracing: not in this run: {why}");
            *held(&NOT) = Some(why);
        }
    }
    Ok(())
}

/// The frames are traced. (One word, asked at every dispatch.)
#[inline]
pub(crate) fn is_on() -> bool {
    ON.load(Relaxed)
}

/// The title's calls go through ours.
#[inline]
pub(super) fn is_there() -> bool {
    THERE.load(Relaxed)
}

/// A frame begins: whether it is traced, and since which change.
pub(crate) fn begins() -> Option<u64> {
    let on = ASKED.load(Relaxed) && (rr::makes() || noisy()) && hooks::rays();
    if ON.swap(on, Relaxed) != on {
        EPOCH.fetch_add(1, AcqRel);
        tracing::info!("path tracing: {}", if on { "the frames are traced from here on" } else { "the title's own light from here on" });
    }
    on.then(|| EPOCH.load(Acquire))
}

/// The title makes its targets anew, or lets go of them.
pub(crate) fn forget() {
    *held(&LIT) = None;
    found::forget();
}

/// What it does now, for the menu.
pub(crate) fn status() -> String {
    said(ASKED.load(Relaxed), THERE.load(Relaxed), ON.load(Relaxed), held(&NOT).as_deref(), &rr::state())
}

fn said(asked: bool, there: bool, on: bool, not: Option<&str>, rr: &rr::State) -> String {
    match (asked, there, on) {
        (false, ..) => "Path tracing is off".into(),
        (true, false, _) => match not {
            Some(why) => format!("No path tracing: {why}"),
            None => "Path tracing: from the next start on".into(),
        },
        (true, true, true) => "Path tracing: on".into(),
        (true, true, false) => match rr {
            rr::State::Off => "No path tracing: turn on Ray Reconstruction, which takes the noise out of it".into(),
            rr::State::Not(why) => format!("No path tracing without Ray Reconstruction: {why}"),
            _ => "Path tracing: on, waits for the next picture".into(),
        },
    }
}

/// Something could not be traced, and the title's own picture stood in. Each reason is said once.
pub(crate) fn refused(why: &str) {
    static SAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    if held(&SAID).get_or_insert_default().insert(why.to_owned()) {
        tracing::warn!("path tracing: the title's own light stood in: {why}");
    }
}

// ---- What the title says -------------------------------------------------------------------------------------------------------------------

/// The brightest light of the sky. `direction`: to it, of length one, with z up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct KeyLight {
    pub(crate) direction: [f32; 3],
    pub(crate) radiance: [f32; 3],
    pub(crate) is_sun: bool,
}

impl KeyLight {
    /// It is the sun, above the ground, and bright enough to throw a shadow.
    pub(crate) fn shines(&self) -> bool {
        self.is_sun && self.direction[2] > 0.0 && self.radiance.iter().any(|&v| v > 1e-4)
    }
}

/// The title's two structures for rays: what is within `near` metres of the eye, and the rest. `handles`: the records of their views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Scene {
    pub(crate) handles: [u64; 2],
    pub(crate) roots: [u64; 2],
    pub(crate) near: f32,
}

/// The records of their geometries, in the title's memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hits {
    pub(crate) address: u64,
    pub(crate) bytes: u64,
    pub(crate) count: u32,
}

/// A picture of light that is to be filled. `objects` are its depth, its surfaces, the title's own picture and ours; `views` the records of views of the
/// last two.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Light {
    /// The sun's mask, and not the indirect light.
    pub(crate) sun: bool,
    pub(crate) serial: u64,
    pub(crate) size: [u32; 2],
    pub(crate) objects: [usize; 4],
    pub(crate) views: [u64; 2],
    pub(crate) camera: Camera,
    pub(crate) jitter: [f32; 2],
    pub(crate) key: Option<KeyLight>,
    pub(crate) scene: Option<Scene>,
    pub(crate) hits: Option<Hits>,
    /// The record of the exposure's view, and how many bytes it has.
    pub(crate) exposure: Option<(u64, u64)>,
}

// ---- Filling a picture ---------------------------------------------------------------------------------------------------------------------

/// What the last lit frame's rays went through, for [`guide`]: the depth it was lit with, the frame, and the structures.
static LIT: Mutex<Option<(u32, u64, record::Roots)>> = Mutex::new(None);

/// Traces the picture of light `l` into the title's list `list`. `false`: it is as it was.
pub(crate) fn light(list: usize, l: &Light) -> bool {
    let mut went = Err("the list is nobody's".to_owned());
    hooks::recording(list, |rec| went = traced(rec, l));
    went.map_err(|why| refused(&format!("{}: {why}", if l.sun { "the sun" } else { "indirect light" }))).is_ok()
}

/// Puts the title's own picture there.
pub(crate) fn stock(list: usize, l: &Light) -> bool {
    let mut went = Err("the list is nobody's".to_owned());
    hooks::recording(list, |rec| went = copied(rec, l));
    went.map_err(|why| refused(&format!("its picture could not be copied: {why}"))).is_ok()
}

fn texture(r: &Renderer, what: &str, object: usize, written: bool, size: [u32; 2]) -> Result<Arc<Tex>, String> {
    let other = || match resources::what(object)? {
        What::Texture { address, .. } if address != 0 => r.textures.get(r.textures.target_at(address).or_else(|| r.textures.copied_at(address))?),
        _ => None,
    };
    let tex = r.texture(object, written).or_else(other).ok_or_else(|| format!("{what} is no texture of ours"))?;
    if record::fits(&tex.resource, size) { Ok(tex) } else { Err(format!("{what} has another size than {size:?}")) }
}

/// The format the title's view of a texture has.
fn format(r: &Renderer, what: &str, record: u64, object: usize, tex: &Tex) -> Result<DXGI_FORMAT, String> {
    hooks::place_of(record).ok_or_else(|| format!("{what}: its view has no place"))?;
    let first = |desc: Option<[u32; 10]>| desc.map_or(0, |d| d[0]);
    // SAFETY: a persistent record the title lights with.
    let (asked, unordered) = match unsafe { r.views.read(record) } {
        Some(Says::Shader { resource, desc }) if resource.object == object => (first(desc), false),
        Some(Says::Unordered { resource, desc }) if resource.object == object => (first(desc), true),
        Some(Says::Placed { unordered, desc, .. }) => {
            let address = r.space.title_address(u64::from(desc[10]) | u64::from(desc[11]) << 32);
            let there = r.textures.target_at(address).or_else(|| r.textures.copied_at(address));
            if there != Some(object) && !there.and_then(|o| r.textures.get(o)).is_some_and(|t| t.id == tex.id) {
                return Err(format!("{what}: its view is of another"));
            }
            (desc[0], unordered)
        }
        _ => return Err(format!("{what}: its view is of another")),
    };
    tex.view_format(asked, unordered, 0).map(|f| DXGI_FORMAT(f as i32)).ok_or_else(|| format!("{what} cannot be read in the format {asked}"))
}

/// The title's picture and ours, and the title's format.
fn pair(r: &Renderer, l: &Light) -> Result<([Arc<Tex>; 2], DXGI_FORMAT), String> {
    let [_, _, from, to] = l.objects;
    let stock = texture(r, "the title's picture", from, true, l.size)?;
    let ours = texture(r, "ours", to, true, l.size)?;
    let has = format(r, "the title's picture", l.views[0], from, &stock)?;
    let wants = record::Lane::of(l).format();
    if format(r, "ours", l.views[1], to, &ours)? != wants || stock.id == ours.id || has != wants && (l.sun || has != DXGI_FORMAT_R9G9B9E5_SHAREDEXP) {
        return Err(format!("its picture is in the format {}", has.0));
    }
    Ok(([stock, ours], has))
}

fn copied(rec: &mut Recorder, l: &Light) -> Result<(), String> {
    static PASS: Mutex<Option<Pass>> = Mutex::new(None);
    let r = rec.renderer();
    let (pair, has) = pair(&r, l)?;
    let mut went = Ok(());
    // SAFETY: the title's thread for this list; two textures of one size, at home in a list of our own.
    let there = unsafe {
        rec.aside(&pair, |list| {
            let [from, to] = pair.each_ref().map(|t| &t.resource);
            if has == record::Lane::of(l).format() {
                return list.CopyResource(to, from);
            }
            went = (|| {
                let mut pass = held(&PASS);
                if pass.is_none() {
                    *pass = Some(Pass::new(&r.device, include_bytes!("../../shaders/pt/pt_stock.dxil"), 1, 1, 1)?);
                }
                let pass = pass.as_mut().ok_or("no program")?;
                let scratch = if record::is_written(to, DXGI_FORMAT_R16G16B16A16_FLOAT) { None } else { Some(record::scratch(&r.device, l.size)?) };
                let to_write = scratch.as_ref().unwrap_or(to);
                turn(list, from, Is::Home, Is::Read);
                turn(list, to_write, Is::Home, Is::Written);
                pass.run(&r.device, list, &[0], &[Some((from, has))], &[(to_write, DXGI_FORMAT_R16G16B16A16_FLOAT)], l.size.map(|n| n.div_ceil(8)));
                turn(list, to_write, Is::Written, Is::Home);
                turn(list, from, Is::Read, Is::Home);
                if let Some(s) = &scratch {
                    list.CopyResource(to, s);
                }
                Ok(())
            })();
        })
    };
    if there { went } else { Err("there is no list".into()) }
}

fn traced(rec: &mut Recorder, l: &Light) -> Result<(), String> {
    let r = rec.renderer();
    let ([stock, ours], has) = pair(&r, l)?;
    let roots = record::Roots::of(&r, l.scene.as_ref().ok_or("the title has no structures for rays")?)?;
    let depth = texture(&r, "depth", l.objects[0], false, l.size)?;
    let surfaces = texture(&r, "the surfaces", l.objects[1], false, l.size)?;
    let depth_read = depth.view_format(0, false, 0).ok_or("depth cannot be read")?;
    if surfaces.view_format(DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32, false, 0) != Some(DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32) {
        return Err("the surfaces are in another format".into());
    }
    let mut used = vec![depth.clone(), surfaces.clone(), stock.clone(), ours.clone()];
    if (1..used.len()).any(|i| used[..i].iter().any(|t| t.id == used[i].id)) {
        return Err("two of its pictures are one".into());
    }
    let lens = l.camera.lens(l.size, l.jitter).ok_or("the camera is none")?;
    let found = found::for_depth(&r, depth.id, &mut used);
    let reads = [(&depth.resource, DXGI_FORMAT(depth_read as i32)), (&surfaces.resource, DXGI_FORMAT_R8G8B8A8_UNORM), (&stock.resource, has)];
    let work = record::Work { lane: record::Lane::of(l), lens, size: l.size, index: l.serial as u32, key: l.key, hits: l.hits, exposure: l.exposure, found };
    let mut went = Err("there is no list".to_owned());
    // SAFETY: the title's thread for this list; all textures are at home in a list of our own.
    unsafe {
        rec.aside(&used, |list| {
            let more = &used[4..];
            more.iter().for_each(|t| turn(list, &t.resource, Is::Home, Is::Read));
            went = record::record(&r, list, &work, &roots, reads, &ours.resource);
            more.iter().for_each(|t| turn(list, &t.resource, Is::Read, Is::Home));
        });
    }
    went?;
    *held(&LIT) = Some((depth.id, frames::now(), roots));
    static FIRST: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    if !FIRST[usize::from(l.sun)].swap(true, Relaxed) {
        tracing::info!("path tracing: {} is traced, {} x {}", if l.sun { "the sun" } else { "indirect light" }, l.size[0], l.size[1]);
    }
    Ok(())
}

/// Ray Reconstruction is told how far mirrored rays went: where the title traced none on a smooth surface, one is traced here. Only behind a frame that
/// was lit by ours. `textures`: depth, the surfaces as the library gets them, and the distances, which are read and written; all at home.
pub(super) fn guide(r: &Renderer, list: &ID3D12GraphicsCommandList7, depth: u32, textures: [super::passes::Seen<'_>; 3], view: &rr::View, size: [u32; 2], jitter: [f32; 2], inverted: bool) {
    let Some((of, when, roots)) = *held(&LIT) else { return };
    if of != depth || frames::now().abs_diff(when) > 1 {
        return;
    }
    let went = (|| {
        // (Its camera looks along +z.)
        let (mut world, mut projection) = (view.of_world(), view.projection);
        world.iter_mut().for_each(|row| row[2] = -row[2]);
        projection[2].iter_mut().for_each(|v| *v = -*v);
        let lens = camera::Lens::of(world, projection, size, jitter, inverted).ok_or("the camera is none")?;
        let work = record::Work { lane: record::Lane::Guide, lens, size, index: when as u32, key: None, hits: None, exposure: None, found: found::Found::default() };
        record::record(r, list, &work, &roots, textures, textures[2].0)
    })();
    if let Err(why) = went {
        refused(&format!("what Ray Reconstruction is told of mirrored rays: {why}"));
    }
}

/// A frame is over.
pub(super) fn frame(r: &Renderer) {
    record::retire(r, is_on());
}
