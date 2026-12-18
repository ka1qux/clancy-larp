//! The colour of a presented frame without the title's interface, for
//! frame generation's UI exclusion (DLSS-G's `DLSSG.HUDLess`, FSR's
//! `hudless`): where the interface is drawn into the texture the title
//! presents by one triangle of the interface composite, the texture as it
//! is before that draw is copied into one of our textures in front of it,
//! and the present after the list's submission tags the frame with the
//! copy. Mirrors `victory-gpu`'s `streamline.rs` hudless capture.
//!
//! A copy is recorded by [`before_target_draw`], called from
//! `crate::draw` before a draw into a single colour target with no
//! depth, while frame generation is on ([`wanted`]): the target is one
//! the title presents ([`SHOWN`]) and the draw is the title's interface
//! composite ([`INTERFACE_COMPOSITE`]; `triangle`: one triangle, one
//! instance). One copy a list ([`crate::host::HostList::hudless`]); a
//! list that recorded one has it taken at its submission
//! ([`submitted`], from `crate::host`), and the present of its target
//! ([`presented`], from `crate::dlssfg`) takes the first copy submitted
//! for it since the target's last present.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, ID3D12Resource,
};
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::HostPipeline;

/// The title's interface composite where the interface is no plane of the
/// present: one triangle that blends the interface target over the
/// frame's colour, the frame's last draw into the texture it presents.
/// The hashes are the shaders' content hashes (`pipeline.rs` `Shader::hash`,
/// blake3's first 16 hex digits), as `victory-gpu` names the same draw.
pub(crate) const INTERFACE_COMPOSITE: [&str; 2] = ["0602c2384acbb3b2", "a78d088fa55aa495"];

/// Under the title's HDR10 output the interface is no plane of the present
/// and its composite does not draw into the texture presented: this
/// composite (one triangle, blended as [`INTERFACE_COMPOSITE`]) lays the
/// interface target (8-bit) over the HDR picture, and [`HDR_FINAL`] then
/// encodes that picture into the presented texture. The picture is copied
/// in front of the composite ([`before_target_draw`]), and the final pass is
/// drawn once more from that copy ([`before_hdr_final`]).
pub(crate) const INTERFACE_COMPOSITE_HDR: [&str; 2] = ["88f437208de70cbf", "6cf64d35bc433830"];

/// The title's last pass under HDR10 output: one triangle that reads the
/// picture (with the interface) and writes it HDR10-encoded into the texture
/// it presents.
pub(crate) const HDR_FINAL: [&str; 2] = ["8652ce3974dde3c4", "76cf21306691cd0c"];

fn runs(pipeline: &HostPipeline, hashes: &[&str; 2]) -> bool {
    hashes.iter().all(|hash| pipeline.stages.iter().any(|s| s.shader.hash == *hash))
}

/// Whether `pipeline` is the title's final pass under HDR10 output ([`HDR_FINAL`]).
pub(crate) fn is_hdr_final(pipeline: &HostPipeline) -> bool {
    runs(pipeline, &HDR_FINAL)
}

/// Whether draws are looked at for the colour without the interface:
/// frame generation is on (`crate::dlssfg`, or Streamline's `crate::slfg`,
/// which never runs `crate::dlssfg`'s own present, so `generated_each`
/// stays 0 there), and the capture has not been
/// switched off with `CLANCY_FG_HUDLESS=0` (the escape hatch if the composite
/// detection ever misbehaves on a machine: frame generation then works
/// exactly as it did before this capture existed).
#[inline]
pub(crate) fn wanted() -> bool {
    static OFF: AtomicBool = AtomicBool::new(false);
    static CHECKED: AtomicBool = AtomicBool::new(false);
    if !CHECKED.load(Ordering::Relaxed) {
        let off = std::env::var("CLANCY_FG_HUDLESS")
            .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"));
        OFF.store(off, Ordering::Relaxed);
        CHECKED.store(true, Ordering::Relaxed);
        if off {
            tracing::info!("hudless: CLANCY_FG_HUDLESS=0, interface capture off");
        }
    }
    !OFF.load(Ordering::Relaxed)
        && (crate::dlssfg::generated_each() != 0
            || crate::latewarp::active()
            || (crate::slfg::live() && crate::dlssfg::asked_count() != 0))
}

/// Presents so far: an HDR picture copied in front of the interface
/// composite is the frame's only until the next present.
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// HDR10 output: the copy of the picture taken in front of the interface
/// composite ([`INTERFACE_COMPOSITE_HDR`]), until the final pass of the same
/// frame reads it.
struct HdrCopy {
    /// The host texture copied (its address): the picture the final pass reads.
    input: usize,
    /// [`PRESENTS`] when it was taken.
    present: u64,
    texture: ID3D12Resource,
}

static HDR_PENDING: Mutex<Option<HdrCopy>> = Mutex::new(None);

/// HDR10 output: our two textures like the picture, the copy without the
/// interface and the picture with it kept aside while the final pass is
/// drawn from the copy. Both rest in `COPY_DEST`.
struct HdrTextures {
    width: u64,
    height: u32,
    format: i32,
    before: ID3D12Resource,
    saved: ID3D12Resource,
}

static HDR_TEXTURES: Mutex<Option<HdrTextures>> = Mutex::new(None);

/// [`HdrTextures`] like `like` (made again for another size or format);
/// `None` if `like` is no plain 2D texture or they cannot be made.
fn hdr_textures(like: &ID3D12Resource) -> Option<(ID3D12Resource, ID3D12Resource)> {
    // SAFETY: a live texture.
    let desc = unsafe { like.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.DepthOrArraySize != 1
        || desc.MipLevels != 1
        || desc.SampleDesc.Count != 1
    {
        return None;
    }
    let mut held = lock(&HDR_TEXTURES);
    if held.as_ref().is_none_or(|h| h.width != desc.Width || h.height != desc.Height || h.format != desc.Format.0) {
        let mut ours = desc;
        ours.Flags = D3D12_RESOURCE_FLAG_NONE;
        ours.Alignment = 0;
        let before = crate::dlssfg::texture(&ours, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let saved = crate::dlssfg::texture(&ours, D3D12_RESOURCE_STATE_COPY_DEST)?;
        *held = Some(HdrTextures { width: desc.Width, height: desc.Height, format: desc.Format.0, before, saved });
    }
    let h = held.as_ref()?;
    Some((h.before.clone(), h.saved.clone()))
}

/// HDR10 output, before the interface composite into `target` (`texture`,
/// its host texture): the picture as it is, copied into ours, for the final
/// pass of this frame ([`before_hdr_final`]). The first composite of a frame
/// into a picture only.
fn hdr_before_composite(list: &HostList, target: This, texture: &ID3D12Resource) {
    HUD_COUNTS[HUD_COMPOSITES].fetch_add(1, Ordering::Relaxed);
    let input = texture.as_raw() as usize;
    let present = PRESENTS.load(Ordering::Relaxed);
    if lock(&HDR_PENDING).as_ref().is_some_and(|p| p.input == input && p.present == present) {
        HUD_COUNTS[HUD_AGAIN].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let Some(host_texture) = crate::resource::host_copy(target) else { return };
    let Some(layout) = list.layout_now(&host_texture) else { return };
    let Some((before, _)) = hdr_textures(texture) else { return };
    crate::cardzones::own(list, CARD_COPY);
    let [to, back] = crate::barriers::around(texture, crate::barriers::WHOLE, layout, crate::barriers::ACCESS_COPY_SOURCE);
    crate::barriers::record_textures(&list.list, &[to]);
    // SAFETY: an open list; the source is in a copy-source layout in it, ours
    // a copy's destination, made like it.
    unsafe { list.list.CopyResource(&before, texture) };
    crate::barriers::record_textures(&list.list, &[back]);
    list.keep(&before);
    list.hold(Box::new(host_texture));
    *lock(&HDR_PENDING) = Some(HdrCopy { input, present, texture: before });
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Ordering::Relaxed) {
        // SAFETY: a live texture.
        let desc = unsafe { texture.GetDesc() };
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            format = desc.Format.0,
            "frame generation: HDR10 output: the picture is copied in front of the interface composite (first time)"
        );
    }
}

/// HDR10 output, right before the title's final pass ([`HDR_FINAL`]) into
/// `target` from the picture `input`, with everything of the draw set: if
/// the picture was copied in front of this frame's interface composite, the
/// pass is drawn (`draw`) from that copy first, the result copied as the
/// frame's colour without the interface (taken at the present as the
/// copies in front of [`INTERFACE_COMPOSITE`] are), and the picture with the
/// interface put back for the title's own draw that follows.
pub(crate) fn before_hdr_final(list: &HostList, target: This, input: This, draw: impl FnOnce()) {
    let (Some(shown), Some(picture)) = (crate::resource::host_resource(target), crate::resource::host_resource(input))
    else {
        return;
    };
    let shown_addr = shown.as_raw() as usize;
    if !SHOWN.iter().any(|s| s.load(Ordering::Relaxed) == shown_addr) {
        return;
    }
    let present = PRESENTS.load(Ordering::Relaxed);
    let copy = {
        let mut pending = lock(&HDR_PENDING);
        if !pending.as_ref().is_some_and(|p| p.input == picture.as_raw() as usize && p.present == present) {
            return;
        }
        let Some(copy) = pending.take() else { return };
        copy
    };
    if list.hudless() != 0 {
        HUD_COUNTS[HUD_AGAIN].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let (Some(shown_copy), Some(picture_copy)) = (crate::resource::host_copy(target), crate::resource::host_copy(input))
    else {
        return;
    };
    let (Some(shown_layout), Some(picture_layout)) = (list.layout_now(&shown_copy), list.layout_now(&picture_copy))
    else {
        return;
    };
    let Some((_, saved)) = hdr_textures(picture) else { return };
    let id = HUD_NEXT_ID.fetch_add(1, Ordering::Relaxed) + 1;
    let Some(out) = hudless_texture(shown, id) else { return };
    crate::cardzones::own(list, CARD_COPY);
    use crate::barriers::{ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, WHOLE, around, record_textures};
    use crate::host::transition;
    let l = &list.list;
    let [read, read_back] = around(picture, WHOLE, picture_layout, ACCESS_COPY_SOURCE);
    let [write, write_back] = around(picture, WHOLE, picture_layout, ACCESS_COPY_DEST);
    // SAFETY: an open list; every copy is bracketed by barriers into a copy
    // layout and back to the one the draw's own preparation left; ours rest
    // in COPY_DEST and are moved to COPY_SOURCE around their reads. Copies
    // between textures made alike.
    unsafe {
        // The picture with the interface aside, the copy without it in its place.
        record_textures(l, &[read]);
        l.CopyResource(&saved, picture);
        record_textures(l, &[read_back]);
        l.ResourceBarrier(&[transition(&copy.texture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        record_textures(l, &[write]);
        l.CopyResource(picture, &copy.texture);
        record_textures(l, &[write_back]);
        l.ResourceBarrier(&[transition(&copy.texture, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
    }
    // The final pass without the interface, into the texture presented.
    draw();
    let [shown_read, shown_back] = around(shown, WHOLE, shown_layout, ACCESS_COPY_SOURCE);
    // SAFETY: as above.
    unsafe {
        record_textures(l, &[shown_read]);
        l.CopyResource(&out, shown);
        record_textures(l, &[shown_back]);
        // The picture with the interface back, for the title's own draw.
        l.ResourceBarrier(&[transition(&saved, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        record_textures(l, &[write]);
        l.CopyResource(picture, &saved);
        record_textures(l, &[write_back]);
        l.ResourceBarrier(&[transition(&saved, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
    }
    list.keep(&out);
    list.keep(&saved);
    list.keep(&copy.texture);
    list.hold(Box::new(shown_copy));
    list.hold(Box::new(picture_copy));
    let mut pending = lock(&HUD_PENDING);
    pending.retain(|c| id.saturating_sub(c.id) < 16);
    pending.push(Copied { id, target: shown_addr, texture: out });
    drop(pending);
    list.mark_hudless(id);
    HUD_COUNTS[HUD_COPIES].fetch_add(1, Ordering::Relaxed);
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "frame generation: HDR10 output: the final pass is drawn once more without the interface for the \
             colour without it (first time)"
        );
    }
}

/// The host textures of the last presents (their addresses): the textures
/// the title presents (it has two, in turn).
static SHOWN: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static SHOWN_NEXT: AtomicU32 = AtomicU32::new(0);

/// A copy of a presented texture taken in front of the interface composite.
struct Copied {
    id: u64,
    /// The host texture copied (its address).
    target: usize,
    texture: ID3D12Resource,
}

/// The copies recorded in lists not submitted yet, and those submitted and
/// not presented yet, in submission order.
static HUD_PENDING: Mutex<Vec<Copied>> = Mutex::new(Vec::new());
static HUD_SUBMITTED: Mutex<Vec<Copied>> = Mutex::new(Vec::new());
static HUD_NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// The textures the copies go to in turn (a present reads one while later
/// lists may already be recorded), with their size and format.
struct HudlessTextures {
    size: [u32; 2],
    format: i32,
    textures: [ID3D12Resource; 4],
}

static HUD_TEXTURES: Mutex<Option<HudlessTextures>> = Mutex::new(None);

// Since the last line about it (every ten seconds): copies recorded,
// presents tagged with one, presents with frame generation on that had
// none, composite draws, those after a copy in their list, draws of other
// pipelines into a presented texture, copies with no free texture.
static HUD_COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
const HUD_COPIES: usize = 0;
const HUD_TAGGED: usize = 1;
const HUD_MISSING: usize = 2;
const HUD_COMPOSITES: usize = 3;
const HUD_AGAIN: usize = 4;
const HUD_OTHERS: usize = 5;
const HUD_BUSY: usize = 6;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the card's time in the copy [`before_target_draw`] records goes
/// under (`crate::cardzones`): the draw behind it takes a mark of its own.
pub(crate) const CARD_COPY: &str =
    "layer: frame generation's copy of the colour without the interface";

/// Before a draw of `pipeline` into `target` alone (no depth), with frame
/// generation: if `target` is a texture the title presents and the draw is
/// the title's interface composite ([`INTERFACE_COMPOSITE`]; `triangle`:
/// one triangle, one instance), the target as it is now, the frame
/// without the interface, is copied into a texture of ours, recorded into
/// `list` in front of the draw; the present after the list's submission
/// takes it as the colour without the interface. One copy a list. Other
/// pipelines that draw into a presented texture are named in the log once
/// each with their shader hashes: the interface is in the copy if one of
/// them draws it before the composite, and the hashes say whether the
/// composite's are [`INTERFACE_COMPOSITE`]'s.
pub(crate) fn before_target_draw(list: &HostList, target: This, pipeline: &HostPipeline, triangle: bool) {
    let Some(texture) = crate::resource::host_resource(target) else { return };
    if triangle && runs(pipeline, &INTERFACE_COMPOSITE_HDR) {
        hdr_before_composite(list, target, texture);
        return;
    }
    let shown = texture.as_raw() as usize;
    if !SHOWN.iter().any(|s| s.load(Ordering::Relaxed) == shown) {
        return;
    }
    let composite =
        triangle && INTERFACE_COMPOSITE.iter().all(|hash| pipeline.stages.iter().any(|s| s.shader.hash == *hash));
    if !composite {
        HUD_COUNTS[HUD_OTHERS].fetch_add(1, Ordering::Relaxed);
        static SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        let key = std::ptr::from_ref(pipeline) as usize;
        let mut seen = lock(&SEEN);
        if !seen.contains(&key) && seen.len() < 24 {
            seen.push(key);
            let hashes: Vec<&str> = pipeline.stages.iter().map(|s| s.shader.hash.as_str()).collect();
            tracing::info!(
                pipeline = %pipeline.name,
                state = %pipeline.state,
                triangle,
                hashes = ?hashes,
                after_the_copy_in_its_list = list.hudless() != 0,
                "frame generation: this pipeline draws into the texture the title presents (the scene's \
                 composite does; an interface drawn here before the interface composite would be in the \
                 colour without the interface)"
            );
        }
        return;
    }
    HUD_COUNTS[HUD_COMPOSITES].fetch_add(1, Ordering::Relaxed);
    if list.hudless() != 0 {
        HUD_COUNTS[HUD_AGAIN].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let id = HUD_NEXT_ID.fetch_add(1, Ordering::Relaxed) + 1;
    // The target's host copy and the layout it is in at this point of the
    // list's recording: the copy's barriers bracket from and back to it.
    let Some(host_texture) = crate::resource::host_copy(target) else { return };
    let Some(layout) = list.layout_now(&host_texture) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "frame generation: the presented texture has more than one subresource; no colour without \
                 the interface is copied for it (said once)"
            );
        }
        return;
    };
    let Some(copy) = hudless_texture(texture, id) else { return };
    crate::cardzones::own(list, CARD_COPY);
    // To a layout that holds the copy's read, the copy, back to the layout
    // the draw's own preparation finds it in.
    let [to, back] = crate::barriers::around(texture, crate::barriers::WHOLE, layout, crate::barriers::ACCESS_COPY_SOURCE);
    crate::barriers::record_textures(&list.list, std::slice::from_ref(&to));
    // SAFETY: an open list; the source is in a copy-source layout in it,
    // ours is a copy's destination; same size, one level, formats of one
    // family.
    unsafe { list.list.CopyResource(&copy, texture) };
    crate::barriers::record_textures(&list.list, std::slice::from_ref(&back));
    list.keep(&copy);
    // The host copy outlives the title's release of its resource until the
    // list has run.
    list.hold(Box::new(host_texture));
    let mut pending = lock(&HUD_PENDING);
    pending.retain(|c| id.saturating_sub(c.id) < 16);
    pending.push(Copied { id, target: shown, texture: copy });
    drop(pending);
    list.mark_hudless(id);
    HUD_COUNTS[HUD_COPIES].fetch_add(1, Ordering::Relaxed);
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Ordering::Relaxed) {
        // SAFETY: a live texture.
        let desc = unsafe { texture.GetDesc() };
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            format = desc.Format.0,
            pipeline = %pipeline.name,
            state = %pipeline.state,
            "frame generation: the colour without the interface is copied in front of the title's \
             interface composite (first time)"
        );
    }
}

/// One of the four textures the colour without the interface is copied to
/// (the first of them, from `id` on, that no pending or submitted copy
/// still names), made like `target` in the swap chain's format; `None` if
/// `target` is no plain 2D texture of a format that is shown, or all four
/// are in use.
fn hudless_texture(target: &ID3D12Resource, id: u64) -> Option<ID3D12Resource> {
    // SAFETY: a live texture.
    let desc = unsafe { target.GetDesc() };
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1;
    let format = crate::host::swap_format(desc.Format).filter(|_| plain);
    let Some(format) = format else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                format = desc.Format.0,
                levels = desc.MipLevels,
                samples = desc.SampleDesc.Count,
                "frame generation: the presented texture cannot be copied for the colour without the \
                 interface; none is tagged (said once)"
            );
        }
        return None;
    };
    let size = [desc.Width as u32, desc.Height];
    let mut slot = lock(&HUD_TEXTURES);
    if slot.as_ref().is_none_or(|t| t.size != size || t.format != format.0) {
        let mut ours = desc;
        ours.Format = format;
        ours.Flags = D3D12_RESOURCE_FLAG_NONE;
        ours.Alignment = 0;
        let textures = (0..4)
            .map(|_| crate::dlssfg::texture(&ours, D3D12_RESOURCE_STATE_COPY_DEST))
            .collect::<Option<Vec<_>>>()?;
        let textures: [ID3D12Resource; 4] = textures.try_into().ok()?;
        *slot = Some(HudlessTextures { size, format: format.0, textures });
    }
    let textures = &slot.as_ref()?.textures;
    // A texture a copy still to be presented names is not written over.
    let pending = lock(&HUD_PENDING);
    let submitted = lock(&HUD_SUBMITTED);
    let busy = |t: &ID3D12Resource| {
        let at = t.as_raw() as usize;
        pending.iter().chain(submitted.iter()).any(|c| c.texture.as_raw() as usize == at)
    };
    for i in 0..4 {
        let pick = (id as usize + i) % 4;
        if !busy(&textures[pick]) {
            return Some(textures[pick].clone());
        }
    }
    drop((pending, submitted));
    HUD_COUNTS[HUD_BUSY].fetch_add(1, Ordering::Relaxed);
    None
}

/// A host list that recorded copy `id` of the colour without the interface
/// is submitted (in submission order, before the present that follows it).
pub(crate) fn submitted(id: u64) {
    if id == 0 {
        return;
    }
    let copied = {
        let mut pending = lock(&HUD_PENDING);
        let at = pending.iter().position(|c| c.id == id);
        at.map(|i| pending.swap_remove(i))
    };
    if let Some(copied) = copied {
        let mut submitted = lock(&HUD_SUBMITTED);
        if submitted.len() >= 8 {
            submitted.remove(0);
        }
        submitted.push(copied);
    }
}

/// At a present of host texture `shown`: it is one the title presents
/// ([`SHOWN`]), and the first copy of it submitted since its last present,
/// if any, is the frame's colour without the interface. Called for every
/// present, frame generation or not: a copy is never left for a later
/// frame's present to take.
pub(crate) fn presented(shown: &ID3D12Resource) -> Option<ID3D12Resource> {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
    let shown_addr = shown.as_raw() as usize;
    if !SHOWN.iter().any(|s| s.load(Ordering::Relaxed) == shown_addr) {
        SHOWN[SHOWN_NEXT.fetch_add(1, Ordering::Relaxed) as usize % SHOWN.len()].store(shown_addr, Ordering::Relaxed);
    }
    let mut submitted = lock(&HUD_SUBMITTED);
    let first = submitted.iter().position(|c| c.target == shown_addr).map(|i| submitted.remove(i));
    submitted.retain(|c| c.target != shown_addr);
    if first.is_some() {
        HUD_COUNTS[HUD_TAGGED].fetch_add(1, Ordering::Relaxed);
    } else if wanted() {
        HUD_COUNTS[HUD_MISSING].fetch_add(1, Ordering::Relaxed);
    }
    // Every ten seconds: where the copies stand.
    static REPORT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut report = lock(&REPORT);
    let now = std::time::Instant::now();
    if report.is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(10)) {
        *report = Some(now);
        drop(report);
        let take = |n: usize| HUD_COUNTS[n].swap(0, Ordering::Relaxed);
        tracing::debug!(
            copies = take(HUD_COPIES),
            tagged = take(HUD_TAGGED),
            missing = take(HUD_MISSING),
            composites = take(HUD_COMPOSITES),
            again = take(HUD_AGAIN),
            others = take(HUD_OTHERS),
            busy = take(HUD_BUSY),
            "frame generation: hudless copies, last ten seconds"
        );
    }
    first.map(|c| c.texture)
}
