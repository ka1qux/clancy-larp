//! Path tracing, the engine's side (`crate::render::pt` traces; `docs/PC_RENDER.md`, "Path tracing").
//!
//! The title lights a frame with two pictures it makes beforehand: its indirect light, and how much of the sun arrives. With path tracing two targets
//! of our own stand in for them. They are made and let go of with the title's own (`create`, `destroy`), bound in place of its pictures (`indirect_view`,
//! `sun_bind`), and filled right before the lighting (`lighting`), out of the title's pictures and its structures for rays.
//!
//! The title binds before it lights, so a target is bound only if the last frame's was filled ([`Lane`]), and one that was bound is filled in any case:
//! with the title's own picture where nothing could be traced.
//!
//! Nothing here is in the program unless the player wants it at the start, and only if every place looks as it should ([`sites::GUARDS`]).
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, MutexGuard};

use crate::render::pt::{self, Camera, Hits, KeyLight, Light, Scene};
use crate::title::{get, put};

mod sites;
use sites::*;

/// `DXGI_FORMAT_R16G16B16A16_FLOAT` and `DXGI_FORMAT_R8_UNORM`: the indirect light, and the sun's mask.
const FORMATS: [u8; 2] = [10, 61];
const INDIRECT: usize = 0;
const SUN_MASK: usize = 1;
/// The use of a texture that programs of both kinds read.
const READ: u16 = 0x103;
/// Bytes of a record of a geometry rays can hit.
const RECORD: u64 = 116;

static BASE: AtomicUsize = AtomicUsize::new(0);
static TARGETS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static LANES: [Lane; 2] = [const { Lane::new() }; 2];

/// A variable of the title's.
unsafe fn global<T: Copy>(rva: usize) -> T {
    // SAFETY: a variable of the build the places were compared with; the hooks are only in that one.
    unsafe { get(BASE.load(Relaxed) + rva) }
}

/// A function of the title's as `$t`.
macro_rules! title {
    ($rva:expr, $t:ty) => {
        std::mem::transmute::<usize, $t>(BASE.load(Relaxed) + $rva)
    };
}

// ---- Which frame -------------------------------------------------------------------------------------------------------------------------

/// A frame that is traced. `epoch`: changes whenever tracing begins or ends.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    viewport: usize,
    serial: u64,
    jitter: [f32; 2],
    epoch: u64,
}

static FRAMES: Mutex<[Option<Frame>; 2]> = Mutex::new([None; 2]);
static SERIAL: AtomicU64 = AtomicU64::new(1);

fn frames() -> MutexGuard<'static, [Option<Frame>; 2]> {
    FRAMES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The frame this thread works at, if it is traced.
fn frame() -> Option<Frame> {
    let block = super::thread_block();
    if block == 0 {
        return None;
    }
    // SAFETY: the thread's own block of the title's data.
    let viewport = unsafe { global::<u32>(if get::<u32>(block + 0x12d8) & 0x26 != 0 { RENDERED } else { RECORDED }) };
    frames().get(viewport as usize).copied().flatten()
}

/// The thread's context for graphics, if it has one.
fn context() -> Option<usize> {
    let block = super::thread_block();
    if block == 0 {
        return None;
    }
    // SAFETY: as above, and the context it names.
    unsafe {
        let ctx = get::<usize>(block + 0x12a8);
        (ctx != 0 && get::<u8>(ctx + 0x1220c) == 1).then_some(ctx)
    }
}

/// The world is lit, and not a small picture beside it.
fn is_the_world() -> bool {
    let block = super::thread_block();
    // SAFETY: as above.
    block != 0 && unsafe { get::<u32>(block + 0x9a0) } == 0
}

/// Whether a target of ours stands in for a picture of the title's.
struct Lane {
    /// The epoch of the frame it was last filled for, and one (0: it was not).
    filled: AtomicU64,
    /// The frame it was bound for.
    bound: AtomicU64,
}

impl Lane {
    const fn new() -> Lane {
        Lane { filled: AtomicU64::new(0), bound: AtomicU64::new(0) }
    }

    fn forget(&self) {
        self.was_filled(None);
        self.bound.store(0, Release);
    }

    fn was_filled(&self, epoch: Option<u64>) {
        self.filled.store(epoch.map_or(0, |e| e + 1), Release);
    }

    /// It is about to be bound for a frame: whether it may be.
    fn bind(&self, f: &Frame) -> bool {
        let may = self.filled.load(Acquire) == f.epoch + 1;
        if may {
            self.bound.store(f.serial, Release);
        }
        may
    }

    fn is_bound(&self, f: &Frame) -> bool {
        self.bound.load(Acquire) == f.serial
    }
}

// ---- The title's textures and views --------------------------------------------------------------------------------------------------------

/// The texture a view or target is of.
unsafe fn texture(view: usize) -> usize {
    // SAFETY: a view of the title's.
    if view == 0 { 0 } else { unsafe { get(view + 8) } }
}

/// The object the renderer knows it by.
unsafe fn object(view: usize) -> usize {
    // SAFETY: as above.
    match unsafe { texture(view) } {
        0 => 0,
        // SAFETY: a texture of the title's.
        t => unsafe { get(t + 0x20) },
    }
}

/// The view programs read a target's texture by.
unsafe fn read_view(target: usize) -> Option<usize> {
    // SAFETY: as above.
    unsafe {
        let t = texture(target);
        if t == 0 {
            return None;
        }
        let view = get::<usize>(t + 0x28);
        (texture(view) == t).then_some(view)
    }
}

/// How large a target is.
unsafe fn size_of(target: usize) -> Option<[u32; 2]> {
    // SAFETY: as above.
    unsafe {
        let t = texture(target);
        if t == 0 {
            return None;
        }
        let mip = get::<u8>(target + 0x12) >> 1 & 15;
        let size = [0x38, 0x3a].map(|at| u32::from(get::<u16>(t + at)) >> mip);
        (!size.contains(&0)).then_some(size)
    }
}

/// The title follows the texture's uses.
unsafe fn is_followed(texture: usize) -> bool {
    // SAFETY: as above.
    texture != 0 && unsafe { get::<u16>(texture + 0x12).wrapping_sub(1) < global::<u16>(TRACKED) }
}

unsafe fn is_there(view: usize) -> bool {
    // SAFETY: as above.
    unsafe { is_followed(texture(view)) && object(view) != 0 }
}

/// What `view` shows is read by programs from here on.
unsafe fn is_read(ctx: usize, view: usize) {
    // SAFETY: as above; the title's own function for it, on the thread that records into the context.
    unsafe {
        let t = texture(view);
        if !is_followed(t) {
            return;
        }
        // (Six bytes say which part.)
        let mut part = [u32::MAX, 0xffff];
        std::ptr::copy_nonoverlapping((view + 0x12) as *const u8, part.as_mut_ptr().cast(), 6);
        put(ctx + 0x121a4, 1u8);
        title!(TRANSITION, unsafe extern "system" fn(usize, u8, usize, *const u32, u16))(ctx, 0, t, part.as_ptr(), READ);
    }
}

/// The context's list, behind everything that waited.
unsafe fn list(ctx: usize) -> Option<usize> {
    // SAFETY: as above.
    unsafe {
        let block = ctx + 0x12780;
        title!(FLUSH, unsafe extern "system" fn(usize))(block);
        if get::<usize>(block + 0x48) == 0 {
            title!(TAKE_LIST, unsafe extern "system" fn(usize) -> u64)(block);
        }
        Some(get::<usize>(block + 0x48)).filter(|&l| l != 0)
    }
}

// ---- What is traced ------------------------------------------------------------------------------------------------------------------------

fn key_light(direction: [f32; 3], sun: [f32; 3], strength: f32, tint: [f32; 3]) -> Option<KeyLight> {
    let dot = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
    let length = dot(direction, direction);
    let radiance = tint.map(|v| v * strength);
    let is_one = (0.98..1.02).contains(&length) && radiance.iter().all(|v| v.is_finite());
    is_one.then(|| KeyLight { direction, radiance, is_sun: dot(direction, sun) > 0.9999 * (length * dot(sun, sun)).sqrt() })
}

/// The title's structures for rays: what is near the eye, and the rest.
unsafe fn scene() -> Option<Scene> {
    // SAFETY: the main scene and its lists stay as they are while the title lights.
    unsafe {
        let scene = global::<usize>(MAIN_SCENE);
        let far = u32::from(title!(SELECTOR_GETTER, unsafe extern "system" fn() -> u8)());
        if scene == 0 || far != u32::from(global::<u8>(SELECTOR)) {
            return None;
        }
        let parts = get::<u32>(scene + 0x10c);
        let (views, builds) = (get::<usize>(scene + 8), get::<usize>(scene + 0x18));
        if far == 0 || far >= parts || parts > 64 || views == 0 || builds == 0 || get::<u32>(scene + 4) < parts || get::<u32>(scene + 0x14) < parts {
            return None;
        }
        let valid = title!(VALID_PARTITION, unsafe extern "system" fn(usize, u32) -> u8);
        let pair = [0, far];
        if pair.iter().any(|&i| valid(scene, i) == 0) {
            return None;
        }
        let roots = pair.map(|i| get::<u64>(builds + 0x70 * i as usize + 0x18));
        let views = pair.map(|i| get::<usize>(views + 8 * i as usize));
        if roots.contains(&0) || views.contains(&0) {
            return None;
        }
        let handles = views.map(|v| get::<u64>(v + 0x18));
        // (As it was filled, else as it is asked for.)
        let near = [0x2b0, 0x140].map(|at| get::<f32>(scene + at + 0xe4)).into_iter().find(|r| r.is_finite() && *r > 0.0)?;
        (!handles.contains(&0)).then_some(Scene { handles, roots, near })
    }
}

/// The records of what those structures' geometries are.
unsafe fn hits() -> Option<Hits> {
    // SAFETY: the ring and its buffers stay for as long as the title runs a world.
    unsafe {
        let ring = global::<usize>(HIT_RING);
        if ring == 0 {
            return None;
        }
        let at = title!(RING_INDEX, unsafe extern "system" fn(usize) -> u32)(ring);
        if at >= 16 {
            return None;
        }
        let buffer = get::<usize>(ring + 8 * at as usize);
        if buffer == 0 {
            return None;
        }
        let (address, count, stride) = (get::<u64>(buffer + 0x38), get::<u32>(buffer + 8), u64::from(get::<u16>(buffer + 0xc) & 0xfff));
        (address != 0 && count != 0 && stride == RECORD).then_some(Hits { address, bytes: u64::from(count) * stride, count: count.min(0xffff) })
    }
}

/// The view of the exposure, and that view's record with how many bytes it shows.
unsafe fn exposure() -> Option<(usize, (u64, u64))> {
    // SAFETY: the title's own function for its buffer, which stays.
    unsafe {
        let buffer = title!(EXPOSURE, unsafe extern "system" fn() -> usize)();
        if buffer == 0 {
            return None;
        }
        let bytes = u64::from(get::<u32>(buffer + 8)) * u64::from(get::<u16>(buffer + 0xc) & 0xfff);
        let view = get::<usize>(buffer + 0x28);
        if bytes == 0 || texture(view) != buffer || !is_followed(buffer) {
            return None;
        }
        let handle = get::<u64>(view + 0x18);
        (handle != 0).then_some((view, (handle, bytes)))
    }
}

unsafe fn camera(viewport: usize) -> Camera {
    let at = VIEWPORTS + VIEWPORT_STRIDE * viewport;
    // SAFETY: one of the title's two frames.
    unsafe {
        let [near, far, fov, aspect] = global::<[f32; 4]>(at + 0x6d0);
        Camera { matrix: global(at + 0xc0), near, far, fov, aspect }
    }
}

/// The view of the title's own picture.
unsafe fn stock(lane: usize) -> Option<usize> {
    // SAFETY: the title's variables, as its own function for it reads them (`INDIRECT_VIEW`).
    unsafe {
        if lane == SUN_MASK {
            return read_view(global(SUN_TEXTURE));
        }
        let which = global::<u32>(PARITY);
        if global::<u8>(GI_ENABLED) != 1 || global::<u8>(GI_VALID) != 1 || which > 1 {
            return None;
        }
        let at = 8 * (1 - which as usize);
        let view = global::<usize>(DIFFUSE_SRV + at);
        (texture(view) != 0 && texture(view) == texture(global(DIFFUSE + at))).then_some(view)
    }
}

/// Fills a target: with traced light if that is wanted and can be, else with the title's picture. Whether it is filled.
unsafe fn fill(ctx: usize, lane: usize, trace: bool, f: &Frame, size: [u32; 2], key: Option<KeyLight>) -> bool {
    // SAFETY: as above, on the thread that records into the context.
    unsafe {
        let target = TARGETS[lane].load(Acquire);
        let Some(from) = stock(lane) else { return false };
        let [Some(depth), Some(normals), Some(to)] = [global(DEPTH), global(NORMAL), target].map(|t| read_view(t)) else { return false };
        let views = [depth, normals, from, to];
        if views.iter().any(|&v| !is_there(v)) || size_of(target) != Some(size) {
            return false;
        }
        let exposure = if lane == INDIRECT { exposure() } else { None };
        let light = Light {
            sun: lane == SUN_MASK,
            serial: f.serial,
            size,
            objects: views.map(|v| object(v)),
            views: [from, to].map(|v| get::<u64>(v + 0x18)),
            camera: camera(f.viewport),
            jitter: f.jitter,
            key,
            scene: if trace { scene() } else { None },
            hits: if trace && lane == SUN_MASK { hits() } else { None },
            exposure: exposure.map(|e| e.1),
        };
        views.into_iter().chain(exposure.map(|e| e.0)).for_each(|v| is_read(ctx, v));
        let Some(list) = list(ctx) else { return false };
        trace && pt::light(list, &light) || pt::stock(list, &light)
    }
}

// ---- The title's calls --------------------------------------------------------------------------------------------------------------------

/// The upscaler has the title move the next picture.
unsafe extern "system" fn jitter(upscaler: usize, clip: *const [f32; 2]) {
    // SAFETY: the title's call, with its own arguments; the fields it has just written.
    unsafe {
        let at = global::<u32>(RECORDED) as usize;
        if at < 2 {
            let traced = pt::begins().and_then(|epoch| {
                let jitter = [0x118, 0x120].map(|field| -get::<f32>(upscaler + field + 4 * at));
                // (Depth has to be larger where it is nearer.)
                (get::<u8>(upscaler + 0x147) != 0 && jitter.iter().all(|v| v.is_finite())).then_some((epoch, jitter))
            });
            frames()[at] = traced.map(|(epoch, jitter)| Frame { viewport: at, serial: SERIAL.fetch_add(1, Relaxed), jitter, epoch });
        }
        title!(CLIP_JITTER, unsafe extern "system" fn(usize, *const [f32; 2]))(upscaler, clip);
    }
}

unsafe fn forget() {
    *frames() = [None; 2];
    LANES.iter().for_each(Lane::forget);
    pt::forget();
}

unsafe extern "system" fn create(how: usize) {
    // SAFETY: the title's call; nothing of it is being drawn while its targets are made.
    unsafe {
        title!(CREATE_GUIDES, unsafe extern "system" fn(usize))(how);
        forget();
        let Some(size) = size_of(global(NORMAL)) else {
            tracing::warn!("path tracing: the title has no target for the surfaces; its own light stays");
            return;
        };
        let describe = title!(INIT_DESC, unsafe extern "system" fn(*mut u8, u8, u16, u16, u8, u8, u8, u16, u8));
        let make = title!(CREATE_TARGET, unsafe extern "system" fn(u64, *const u64, usize, *const u8, *const [u32; 4], usize, u32, *mut [u32; 4]) -> usize);
        for (target, format) in TARGETS.iter().zip(FORMATS) {
            let mut desc = [0u8; 16];
            describe(desc.as_mut_ptr(), format, size[0] as u16, size[1] as u16, 1, 0, 0xff, 1, 1);
            let new = make(0, &0, target.load(Acquire), desc.as_ptr(), &[0; 4], 0, 0x88, &mut [0; 4]);
            target.store(new, Release);
            if new == 0 {
                tracing::warn!("path tracing: the title makes no target of format {format}; its own light stays there");
            }
        }
    }
}

unsafe extern "system" fn destroy() {
    // SAFETY: as above.
    unsafe {
        forget();
        for target in &TARGETS {
            match target.swap(0, AcqRel) {
                0 => {}
                t => title!(RELEASE_TARGET, unsafe extern "system" fn(usize))(t),
            }
        }
        title!(DESTROY_GUIDES, unsafe extern "system" fn())();
    }
}

/// Our target in place of the title's picture: where it is bound, if it may be, and where its use changes, if it was.
unsafe fn ours(lane: usize, binds: bool) -> Option<usize> {
    let f = frame()?;
    let target = TARGETS[lane].load(Acquire);
    // SAFETY: a target of the title's making.
    unsafe {
        read_view(target)?;
        let is = if binds { is_there(stock(lane)?) && LANES[lane].bind(&f) } else { LANES[lane].is_bound(&f) };
        is.then_some(target)
    }
}

unsafe fn indirect(binds: bool) -> usize {
    // SAFETY: the title's call.
    unsafe {
        let own = title!(INDIRECT_VIEW, unsafe extern "system" fn() -> usize)();
        ours(INDIRECT, binds).and_then(|t| read_view(t)).unwrap_or(own)
    }
}

unsafe extern "system" fn indirect_bound() -> usize {
    // SAFETY: the title's call.
    unsafe { indirect(true) }
}

unsafe extern "system" fn indirect_changes() -> usize {
    // SAFETY: the title's call.
    unsafe { indirect(false) }
}

unsafe extern "system" fn sun_bound() {
    // SAFETY: the title's call.
    unsafe {
        match ours(SUN_MASK, true) {
            Some(target) => title!(BIND_TEXTURE, unsafe extern "system" fn(u32, usize))(global::<u16>(SUN_KEY).into(), texture(target)),
            None => title!(SUN_BIND, unsafe extern "system" fn())(),
        }
    }
}

unsafe extern "system" fn sun_changes() -> usize {
    // SAFETY: the title's call.
    unsafe {
        match ours(SUN_MASK, false) {
            Some(target) => target,
            None => title!(SUN_TARGET, unsafe extern "system" fn() -> usize)(),
        }
    }
}

/// Which lanes are to be traced and which have to be filled, and what becomes of each.
fn lit(lanes: &[Lane; 2], f: &Frame, wanted: [bool; 2], mut fill: impl FnMut(usize, bool) -> bool) {
    for (i, lane) in lanes.iter().enumerate() {
        let bound = lane.is_bound(f);
        let filled = (wanted[i] || bound) && fill(i, wanted[i]);
        lane.was_filled((wanted[i] && filled).then_some(f.epoch));
        if bound && !filled {
            pt::refused("a target that was bound could not be filled");
        }
    }
}

unsafe extern "system" fn lighting() {
    // SAFETY: the title's call, on the thread that records the lighting.
    unsafe {
        match frame().filter(|_| is_the_world()) {
            Some(f) => {
                let key = key_light(global(DIRECTION), global(SUN), global(STRENGTH), global(TINT));
                let wanted = [true, key.is_some_and(|k| k.shines())];
                let (ctx, size) = (context(), size_of(global(DEPTH)));
                lit(&LANES, &f, wanted, |lane, trace| match (ctx, size) {
                    (Some(ctx), Some(size)) => fill(ctx, lane, trace, &f, size, key),
                    _ => false,
                });
            }
            None => LANES.iter().for_each(|l| l.was_filled(None)),
        }
        title!(LIGHTING, unsafe extern "system" fn())();
    }
}

// ---- Plants -------------------------------------------------------------------------------------------------------------------------------

/// Where a scene for rays has how it is to be filled, and how it was; and what of that is about plants: whether they sway, how far out (metres), and
/// how coarsely they are thinned out.
const ASKED: usize = 0x140;
const FILLED: usize = 0x2b0;
const SWAY: usize = 0x44;
const SWAYS_TO: usize = 0x48;
const THINNED: usize = 0x4c;
/// The scene was last filled with every plant.
static EVERY_PLANT: AtomicBool = AtomicBool::new(false);

/// The scene for rays is filled. The title thins out the plants in it; for the traced sun they are all there, and those near the eye sway.
unsafe extern "system" fn insert(scene: usize) {
    // SAFETY: the title's call; the scene's settings are read by the function called last, and by nobody meanwhile.
    unsafe {
        if scene != 0 && scene == global::<usize>(MAIN_SCENE) {
            let all = pt::is_on();
            let was = EVERY_PLANT.swap(all, Relaxed);
            let asked = || (get::<u8>(scene + ASKED + SWAY), get::<f32>(scene + ASKED + SWAYS_TO), get::<f32>(scene + ASKED + THINNED));
            if let Some((sways, to, thinned)) = if all { Some((1, 48.0, 0.0)) } else { was.then(asked) } {
                put(scene + FILLED + SWAY, sways);
                put(scene + FILLED + SWAYS_TO, to);
                put(scene + FILLED + THINNED, thinned);
            }
        }
        title!(INSERT, unsafe extern "system" fn(usize))(scene);
    }
}

// ---- Into the program ---------------------------------------------------------------------------------------------------------------------

/// A call or jump of the title's that goes to us.
#[derive(Clone, Copy)]
struct Edit {
    at: usize,
    old: [u8; 5],
    ours: usize,
}

impl Edit {
    fn new(opcode: u8, at: usize, to: usize, ours: usize) -> Edit {
        let mut old = [opcode; 5];
        old[1..].copy_from_slice(&(to as i32 - at as i32 - 5).to_le_bytes());
        Edit { at, old, ours }
    }
}

fn edits() -> [Edit; 10] {
    let call = |at, to, ours| Edit::new(0xE8, at, to, ours);
    let (create, indirect_bound) = (create as *const () as usize, indirect_bound as *const () as usize);
    [
        Edit::new(0xE9, 0x356_3140, CREATE_GUIDES, create),
        call(0x56f_ef0c, CREATE_GUIDES, create),
        call(0x355_cb6e, DESTROY_GUIDES, destroy as *const () as usize),
        call(0x28e_f664, CLIP_JITTER, jitter as *const () as usize),
        call(0x15b_6596, LIGHTING, lighting as *const () as usize),
        call(0x20_667b, INDIRECT_VIEW, indirect_bound),
        call(0x35d_b817, INDIRECT_VIEW, indirect_changes as *const () as usize),
        call(0x1d_9615, SUN_BIND, sun_bound as *const () as usize),
        call(0x35d_bf42, SUN_TARGET, sun_changes as *const () as usize),
        call(0x16e_fab6, INSERT, insert as *const () as usize),
    ]
}

/// The first place that is not as it should be.
fn other(base: usize, edits: &[Edit]) -> Option<usize> {
    let all = GUARDS.iter().copied().chain(edits.iter().map(|e| (e.at, e.old.as_slice())));
    // SAFETY: inside the program mapped there.
    all.into_iter().find(|&(at, bytes)| unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } != bytes).map(|(at, _)| at)
}

/// Has the title's calls go to us, all of them or none. `Ok(Err(..))`: none, and why. An error: some are ours and could not be put back, and the title
/// must not start.
///
/// # Safety
/// The title is mapped at `base`, for good, and none of its code has run.
pub(crate) unsafe fn install(base: usize) -> Result<Result<(), String>, String> {
    let edits = edits();
    if super::split::wanted() {
        return Ok(Err("the lighting is recorded in parts (CLANCY_LIGHTING_PARTS)".into()));
    }
    if let Some(at) = other(base, &edits) {
        return Ok(Err(format!("the program is another at +{at:#x}")));
    }
    BASE.store(base, Relaxed);
    for (i, e) in edits.iter().enumerate() {
        let at = base + e.at;
        // SAFETY: a call or a tail jump whose bytes were compared; ours has the signature of what it went to, and nobody runs it yet.
        let done = unsafe { if e.old[0] == 0xE9 { clancy_native_loader::jmp_site(at, &e.old, e.ours) } else { clancy_native_loader::call_site(at, &e.old, e.ours) } };
        if let Err(why) = done {
            // SAFETY: what was written just now goes back.
            unsafe { edits[..i].iter().try_for_each(|e| back(base + e.at, &e.old)) }?;
            return Ok(Err(format!("the program could not be changed at +{:#x}: {why}", e.at)));
        }
    }
    Ok(Ok(()))
}

/// # Safety
/// As [`install`].
unsafe fn back(at: usize, old: &[u8; 5]) -> Result<(), String> {
    // SAFETY: by contract.
    unsafe { clancy_native_loader::patch(at, &get::<[u8; 5]>(at), old) }.map_err(|e| format!("path tracing: the program could not be put back as it was: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Frame = Frame { viewport: 0, serial: 7, jitter: [0.0; 2], epoch: 3 };

    #[test]
    fn a_target_is_bound_only_behind_one_that_was_filled_and_then_always_filled() {
        let lanes = [const { Lane::new() }; 2];
        let next = Frame { serial: 8, ..F };
        // Nothing was filled: nothing is bound, and the first frame is only traced.
        assert!(!lanes[0].bind(&F) && !lanes[0].is_bound(&F));
        let mut asked = Vec::new();
        lit(&lanes, &F, [true, false], |lane, trace| {
            asked.push((lane, trace));
            true
        });
        assert_eq!(asked, [(0, true)]);
        // The next one has it. Should it not be wanted any more by then, it is filled all the same, and the frame behind it goes without.
        assert!(lanes[0].bind(&next) && lanes[0].is_bound(&next) && !lanes[0].is_bound(&F) && !lanes[1].bind(&next));
        asked.clear();
        lit(&lanes, &next, [false, false], |lane, trace| {
            asked.push((lane, trace));
            true
        });
        assert_eq!(asked, [(0, false)]);
        assert!(!lanes[0].bind(&Frame { serial: 9, ..F }));
        // Tracing began anew in between: what was filled before does not count.
        lanes[1].was_filled(Some(3));
        assert!(!lanes[1].bind(&Frame { epoch: 4, ..F }) && lanes[1].bind(&F));
        lanes[1].forget();
        assert!(!lanes[1].bind(&F) && !lanes[1].is_bound(&F));
    }

    #[test]
    fn the_brightest_light_is_the_sun_or_it_is_not() {
        let up = [0.0, 0.0, 1.0];
        let light = key_light(up, [0.0, 0.0, 2.0], 3.0, [1.0, 0.5, 0.0]).unwrap();
        assert_eq!((light.radiance, light.is_sun, light.shines()), ([3.0, 1.5, 0.0], true, true));
        assert!(!key_light(up, [1.0, 0.0, 0.0], 3.0, [1.0; 3]).unwrap().shines(), "the moon");
        assert!(!key_light([0.0, 0.0, -1.0], [0.0, 0.0, -1.0], 3.0, [1.0; 3]).unwrap().shines(), "below the ground");
        assert!(!key_light(up, up, 0.0, [1.0; 3]).unwrap().shines(), "dark");
        assert!(key_light([0.5; 3], up, 1.0, [1.0; 3]).is_none() && key_light(up, up, f32::NAN, [1.0; 3]).is_none());
    }

    /// With the game's program (`CLANCY_TEST_GAME_EXE`; it is mapped, never run).
    #[test]
    #[ignore = "needs the game's program"]
    fn every_place_is_as_it_should_be_and_one_that_is_not_changes_nothing() {
        let base = crate::engine::title_exe::mapped();
        let edits = edits();
        assert_eq!(other(base, &edits), None);
        let bytes = || edits.map(|e| unsafe { get::<[u8; 5]>(base + e.at) });
        let before = bytes();
        // A byte of the last place is another: none of the others is touched.
        let last = base + INSERT;
        unsafe { put(last, 0x90u8) };
        assert!(unsafe { install(base) }.unwrap().unwrap_err().contains("0x3261fd0"));
        assert_eq!(bytes(), before);
        unsafe { put(last, 0x41u8) };
        unsafe { install(base) }.unwrap().unwrap();
        assert!(bytes().iter().zip(before).all(|(now, was)| now[0] == was[0] && *now != was));
        unsafe { edits.iter().try_for_each(|e| back(base + e.at, &e.old)) }.unwrap();
        assert_eq!(bytes(), before);
        assert_eq!(other(base, &edits), None);
    }
}
