//! When it does nothing and why, what makes it begin anew, what the library is given, and our two programs (on Windows' own card: nobody needs AMD's).
use std::rc::Rc;
use std::sync::MutexGuard;

use super::super::testgpu::{Gpu, committed};
use super::super::textures::Textures as Engines;
use super::*;

const SIZE: [u32; 2] = [32, 16];
const PITCH: u32 = 256;

fn known() -> Known {
    Known { rdna4: true, windows: true, fsr: true, library: true, rays: true, given_up: None }
}

#[test]
fn what_never_changes_is_said_before_what_the_player_can_change() {
    assert_eq!(unused_why(known()), None);
    let refused = Some(Unused::Refused);
    for (k, why) in [
        (Known { rdna4: false, windows: false, library: false, given_up: refused, ..known() }, Unused::Card),
        (Known { windows: false, fsr: false, ..known() }, Unused::Windows),
        (Known { fsr: false, library: false, ..known() }, Unused::Upscaler),
        (Known { library: false, rays: false, ..known() }, Unused::Library),
        (Known { rays: false, given_up: refused, ..known() }, Unused::Rays),
        (Known { given_up: refused, ..known() }, Unused::Refused),
        (Known { given_up: Some(Unused::Memory), ..known() }, Unused::Memory),
    ] {
        assert_eq!(unused_why(k), Some(why));
        assert_ne!(clancy_native_core::i18n::text(why.key()), why.key(), "no text");
    }
}

/// Every draw asks: the answer must be a word in memory, and never a look at the disk.
#[test]
fn what_every_draw_asks_is_settled_once_a_picture() {
    TRACKED.store(true, Relaxed);
    assert!(tracking());
    assert!(!settle(false) && !tracking());
}

#[test]
fn a_picture_needs_room_on_the_card() {
    let gib = |n: u64| n << 30;
    assert!(has_room([gib(6), gib(8)], [1707, 960]) && !has_room([gib(8) - (400 << 20), gib(8)], [1707, 960]));
    assert!(!has_room([gib(7), gib(8)], [3840, 2160]));
}

#[test]
fn radiance_and_vectors_and_bounds() {
    assert_eq!([radiance_ceiling(Some(100.0)), radiance_ceiling(Some(HALF_MOST)), radiance_ceiling(None)], [Some(HALF_MOST), None, None]);
    assert_eq!(vectors_to_uv([-1920.0, -1080.0], [1920, 1080]), [-1.0, -1.0]);
    assert_eq!(vectors_to_uv([0.0, f32::NAN], [2, 4]), [0.5, 0.25]);
    assert_eq!([depth_bounds([0.1, 10000.0]), depth_bounds([0.1, f32::INFINITY])], [[0.0, 9990.0], [0.0, 1.0e6]]);
}

/// The engine's camera: turned about the vertical axis, at a place, moved by so many pixels of [`SIZE`].
fn camera(angle: f32, eye: [f32; 3], lens: f32, pixels: [f32; 2]) -> View {
    let (s, c) = angle.sin_cos();
    let mut words = [0f32; VIEW / 4];
    for (r, row) in [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0], [0.0, 0.0, 0.0, 1.0]].iter().enumerate() {
        for (k, v) in row.iter().enumerate() {
            words[4 * r + k] = *v;
            words[32 + 4 * k + r] = *v;
        }
    }
    (words[16], words[21]) = (lens, 2.0 * lens);
    (words[24], words[25], words[27], words[30]) = (-2.0 * pixels[0] / SIZE[0] as f32, 2.0 * pixels[1] / SIZE[1] as f32, -1.0, 0.1);
    words[48..51].copy_from_slice(&eye.map(|v| -v));
    let mut bytes = [0; VIEW];
    bytes.chunks_exact_mut(4).zip(words).for_each(|(b, w)| b.copy_from_slice(&w.to_le_bytes()));
    View::of(&bytes).unwrap()
}

#[test]
fn it_begins_anew_when_the_camera_is_another() {
    let here = camera(0.5, [10.0, 20.0, 30.0], 1.5, [0.0; 2]);
    assert!(goes_on(&here, &here));
    assert!(goes_on(&here, &camera(0.7, [12.0, 20.0, 30.0], 1.53, [0.3, -0.2])));
    for other in [camera(1.0, [10.0, 20.0, 30.0], 1.5, [0.0; 2]), camera(0.5, [16.0, 20.0, 30.0], 1.5, [0.0; 2]), camera(0.5, [10.0, 20.0, 30.0], 1.7, [0.0; 2])] {
        assert!(!goes_on(&here, &other) && !goes_on(&other, &here));
    }
}

#[test]
fn how_far_a_point_was_for_the_camera_before() {
    let (before, now) = (camera(0.4, [10.0, 20.0, 30.0], 1.5, [0.0; 2]), camera(0.6, [11.0, 20.5, 29.0], 1.5, [0.0; 2]));
    let place = [1.5f32, -2.0, -8.0];
    let axes = now.axes();
    let world: [f32; 3] = std::array::from_fn(|i| now.eye()[i] + (0..3).map(|a| place[a] * axes[a][i]).sum::<f32>());
    // (By the matrix the library gets, which has to say the same.)
    let m = before.of_world();
    let want = (0..3).map(|i| world[i] * m[i][2]).sum::<f32>() + m[3][2];
    let [x, y, z, w] = seen_before(&before, &now);
    assert!((dot(place, [x, y, z]) + w - want).abs() < 1e-3);
    let eye = camera_position(&before.of_world());
    assert!((0..3).all(|k| (eye[k] - before.eye()[k]).abs() < 1e-3), "{eye:?}");
}

// --- The library's side, by one that only looks at what it is given ------------

static GIVEN: Mutex<Vec<(u64, u64, u32, u32, [f32; 3], [f32; 2], [bool; 2])>> = Mutex::new(Vec::new());

unsafe extern "C" fn create(context: *mut *mut c_void, _: *mut Header, _: *const c_void) -> u32 {
    // SAFETY: the caller's place for it; never looked into.
    unsafe { *context = 8 as *mut c_void };
    0
}
unsafe extern "C" fn destroy(_: *mut *mut c_void, _: *const c_void) -> u32 {
    0
}
unsafe extern "C" fn query(_: *mut *mut c_void, _: *mut Header) -> u32 {
    1
}
unsafe extern "C" fn configure(_: *mut *mut c_void, _: *const Header) -> u32 {
    1
}
unsafe extern "C" fn dispatch(_: *mut *mut c_void, desc: *const Header) -> u32 {
    // SAFETY: what `regenerate` made, for the call.
    unsafe {
        let d = &*desc.cast::<DispatchDenoiser>();
        let signal = &*d.header.next.cast::<DispatchSignal>();
        held(&GIVEN).push((d.header.kind, signal.header.kind, d.flags, d.frame_index, d.camera_delta, d.jitter, [signal.header.next.is_null(), d.command_list.is_null()]));
        u32::from(d.frame_index == 99)
    }
}
static LOOKS: Library = Library { create, destroy, query, dispatch, configure };

// --- On the card ----------------------------------------------------------------

fn made(all: &Engines, object: usize, [width, height]: [u32; 2], format: u32, flags: u32) -> Arc<Tex> {
    all.of(object, &[3, 0, 0, 0, width, 0, height, 1 | 1 << 16, format, 1, 0, 0, flags, 0]).unwrap()
}

/// Fills a plane of a texture at home, or reads it.
fn copy(gpu: &Gpu, t: &ID3D12Resource, plane: u32, format: DXGI_FORMAT, buffer: &ID3D12Resource, size: [u32; 2], into: bool) {
    let place = |r: &ID3D12Resource, kind, what| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer nobody releases.
        pResource: unsafe { std::mem::transmute_copy(r) },
        Type: kind,
        Anonymous: what,
    };
    let rows = D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: size[0], Height: size[1], Depth: 1, RowPitch: PITCH } };
    let texture = place(t, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: plane });
    let bytes = place(buffer, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: rows });
    let (to, from) = if into { (&texture, &bytes) } else { (&bytes, &texture) };
    // SAFETY: rows inside the buffer.
    gpu.run(|list| unsafe { list.CopyTextureRegion(to, 0, 0, 0, from, None) });
}

fn fill<const N: usize>(gpu: &Gpu, t: &ID3D12Resource, plane: u32, format: DXGI_FORMAT, size: [u32; 2], texel: impl Fn(u32, u32) -> [u8; N]) {
    let mut rows = vec![0u8; (PITCH * size[1]) as usize];
    for (x, y) in (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (x, y))) {
        let at = (y * PITCH) as usize + x as usize * N;
        rows[at..at + N].copy_from_slice(&texel(x, y));
    }
    let buffer = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, rows.len() as u64, D3D12_RESOURCE_FLAG_NONE);
    gpu.write_buffer(&buffer, 0, &rows);
    copy(gpu, t, plane, format, &buffer, size, true);
}

fn read<const N: usize>(gpu: &Gpu, t: &ID3D12Resource, format: DXGI_FORMAT) -> impl Fn(u32, u32) -> [u8; N] {
    let buffer = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, (PITCH * SIZE[1]).into(), D3D12_RESOURCE_FLAG_NONE);
    copy(gpu, t, 0, format, &buffer, SIZE, false);
    let rows = gpu.read_buffer(&buffer, 0, (PITCH * SIZE[1]).into());
    move |x, y| {
        let at = (y * PITCH) as usize + x as usize * N;
        rows[at..at + N].try_into().unwrap()
    }
}

fn half(h: u16) -> f32 {
    let (e, m) = (i32::from(h >> 10 & 31), f32::from(h & 0x3ff));
    let v = if e == 0 { m * 2f32.powi(-24) } else { (1024.0 + m) * 2f32.powi(e - 25) };
    if h >> 15 != 0 { -v } else { v }
}

fn halves(b: [u8; 8]) -> [f32; 4] {
    std::array::from_fn(|i| half(u16::from_le_bytes([b[2 * i], b[2 * i + 1]])))
}

fn halved(v: [f32; 4]) -> [u8; 8] {
    // (Nought and powers of two, with a sign.)
    let one = |v: f32| if v == 0.0 { 0u16 } else { ((v.abs().log2() as i32 + 15) as u16) << 10 | u16::from(v < 0.0) << 15 };
    let mut b = [0; 8];
    b.chunks_exact_mut(2).zip(v).for_each(|(b, v)| b.copy_from_slice(&one(v).to_le_bytes()));
    b
}

/// Grey light as the engine's samples have it, and as its filters leave it (`2 ^ power`).
fn sample(power: i32) -> [u8; 4] {
    let e = (15 + power) as u32;
    (e << 6 | e << 17 | e << 27).to_le_bytes()
}
fn lit(power: i32) -> [u8; 4] {
    let m = 256u32;
    (m | m << 9 | m << 18 | ((16 + power) as u32) << 27).to_le_bytes()
}
fn bright(b: [u8; 4]) -> f32 {
    let w = u32::from_le_bytes(b);
    (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24)
}

/// The near plane is at 0.1: what lies `z` away has this depth.
fn depth(z: f32) -> [u8; 4] {
    (0.1 / z).to_le_bytes()
}

/// Windows' own card goes wrong inside itself now and then when several tests give it programs at once: they take turns.
static TURN_ON_IT: Mutex<()> = Mutex::new(());

struct Scene {
    gpu: Rc<Gpu>,
    /// Depth, vectors, what surfaces take, how far rays went, whose they are, their light, what the engine makes of it.
    of: [Arc<Tex>; 7],
    guides: [ID3D12Resource; 2],
    ours: Textures,
    /// (The last to go. None: one beside another of the same test.)
    _turn: Option<MutexGuard<'static, ()>>,
}

impl Scene {
    fn new(grid: [u32; 2]) -> Scene {
        let turn = held(&TURN_ON_IT);
        Scene::on(Rc::new(Gpu::software()), grid, Some(turn))
    }

    fn on(gpu: Rc<Gpu>, grid: [u32; 2], turn: Option<MutexGuard<'static, ()>>) -> Scene {
        let all = Engines::new(&gpu.device).unwrap();
        let of = [(SIZE, 20, 2), (SIZE, 34, 5), (SIZE, 19, 2), (grid, 34, 5), (grid, 42, 5), (grid, 26, 5), (SIZE, 42, 5)];
        let mut object = 0;
        let of = of.map(|(size, format, flags)| {
            object += 0x100;
            made(&all, object, size, format, flags)
        });
        let guide = || texture(&gpu.device, SIZE, DXGI_FORMAT_R16G16B16A16_FLOAT).unwrap();
        let guides = [guide(), guide()];
        let ours = Textures::make(&gpu.device, SIZE).unwrap();
        fill(&gpu, &of[0].resource, 0, DXGI_FORMAT_R32_TYPELESS, SIZE, |_, _| depth(8.0));
        fill(&gpu, &of[1].resource, 0, DXGI_FORMAT_R16G16_FLOAT, SIZE, |_, _| [0u8; 4]);
        // (The last row takes none, and the one before it is of the other kind.)
        fill(&gpu, &of[2].resource, 1, DXGI_FORMAT_R8_TYPELESS, SIZE, |_, y| [match y { 15 => 0, 14 => 5, _ => 1u8 }]);
        fill(&gpu, &of[3].resource, 0, DXGI_FORMAT_R16G16_FLOAT, grid, |_, _| [0, 0x49, 0, 0]);
        fill(&gpu, &of[6].resource, 0, DXGI_FORMAT_R32_UINT, SIZE, |_, _| lit(3));
        // Up, a quarter rough; a mirror of a quarter.
        fill(&gpu, &guides[0], 0, DXGI_FORMAT_R16G16B16A16_FLOAT, SIZE, |x, _| halved(if x == 0 { [0.0; 4] } else { [0.25, 0.25, 0.25, 1.0] }));
        fill(&gpu, &guides[1], 0, DXGI_FORMAT_R16G16B16A16_FLOAT, SIZE, |_, _| halved([0.0, 0.0, 1.0, 0.25]));
        Scene { gpu, of, guides, ours, _turn: turn }
    }

    fn engine(&self) -> Engine<'_> {
        let [depth, vectors, takes, far, whose, samples, lit] = &self.of;
        Engine { depth, vectors, takes, far, whose, samples, lit }
    }

    fn prepare(&self, view: &View, before: Option<&View>, told: &Told, scale: Scale, turned: usize) {
        let e = self.engine();
        let words = prep_words(SIZE, view, before, told, e.fits().unwrap(), scale);
        let mut passes = Passes::make(&self.gpu.device).unwrap();
        self.gpu.run(|list| prepare(&self.gpu.device, list, &mut passes.prep, &e, self.guides.each_ref(), &self.ours, turned, &words, scale.words().1).unwrap());
    }
}

const TOLD: Told = Told { to_uv: [1.0, 1.0], jittered: false, planes: [0.1, 1000.0], reset: false };

#[test]
fn a_ray_for_each_pixel_becomes_what_the_library_takes() {
    let s = Scene::new(SIZE);
    // No ray in the second column, one left out in the third; the fourth left the scene; the fifth is endlessly bright, the sixth no number.
    fill(&s.gpu, &s.of[4].resource, 0, DXGI_FORMAT_R32_UINT, SIZE, |x, _| [0x8000_0000u32, u32::MAX, 0xa000_0000].get(x as usize).copied().unwrap_or(0x8000_0000).to_le_bytes());
    fill(&s.gpu, &s.of[3].resource, 0, DXGI_FORMAT_R16G16_FLOAT, SIZE, |x, _| if x == 3 { [0, 0xbc, 0, 0] } else { [0, 0x49, 0, 0] });
    fill(&s.gpu, &s.of[5].resource, 0, DXGI_FORMAT_R11G11B10_FLOAT, SIZE, |x, _| match x {
        4 => sample(16),
        5 => (u32::from_le_bytes(sample(16)) | 1 | 1 << 11 | 1 << 22).to_le_bytes(),
        _ => sample(1),
    });
    let view = camera(0.0, [0.0; 3], 1.5, [0.25, -0.125]);
    s.prepare(&view, None, &TOLD, Scale::Is(2.0), 0);
    let light = read::<8>(&s.gpu, &s.ours.light, DXGI_FORMAT_R16G16B16A16_FLOAT);
    let light = |x, y| halves(light(x, y));
    assert_eq!(light(0, 3), [2.0, 2.0, 2.0, 10.0]);
    // (The engine's 8, without what it multiplies by.)
    assert_eq!([light(1, 3), light(2, 3)], [[4.0, 4.0, 4.0, 65504.0]; 2]);
    assert_eq!(light(3, 3), [2.0, 2.0, 2.0, 65504.0]);
    assert_eq!(light(4, 3), [65504.0, 65504.0, 65504.0, 10.0]);
    assert_eq!(light(5, 3), [0.0, 0.0, 0.0, 10.0]);
    assert_eq!([light(9, 14), light(9, 15)], [[0.0, 0.0, 0.0, 65504.0]; 2]);

    let z = read::<4>(&s.gpu, &s.ours.depth[0], DXGI_FORMAT_R32_TYPELESS);
    assert!((f32::from_le_bytes(z(7, 7)) + 8.0).abs() < 1e-3);
    let normals = halves(read::<8>(&s.gpu, &s.ours.normals, DXGI_FORMAT_R16G16B16A16_FLOAT)(7, 7));
    assert_eq!(normals, [0.5, 0.5, 0.25, 0.0]);
    let mirrors = read::<8>(&s.gpu, &s.ours.specular, DXGI_FORMAT_R16G16B16A16_FLOAT);
    assert!((halves(mirrors(0, 7))[0] - 1e-3).abs() < 1e-5 && halves(mirrors(1, 7)) == [0.25, 0.25, 0.25, 1.0]);
    let motion = read::<8>(&s.gpu, &s.ours.motion, DXGI_FORMAT_R16G16B16A16_FLOAT);
    assert_eq!(halves(motion(7, 7)), [0.0; 4]);
    assert!(s.gpu.complaints().is_empty(), "{:?}", s.gpu.complaints());
}

#[test]
fn a_ray_for_four_pixels_goes_to_those_of_its_depth() {
    let grid = SIZE.map(|v| v / 2);
    let s = Scene::new(grid);
    // From column 9 on it is farther away: the rays of cell 4 are from its right half, which that is.
    fill(&s.gpu, &s.of[0].resource, 0, DXGI_FORMAT_R32_TYPELESS, SIZE, |x, _| depth(if x < 9 { 8.0 } else { 80.0 }));
    fill(&s.gpu, &s.of[4].resource, 0, DXGI_FORMAT_R32_UINT, grid, |x, y| (if y == 5 || y == 6 { 0x2000_0000 } else { u32::from(x == 4) << 24 }).to_le_bytes());
    fill(&s.gpu, &s.of[5].resource, 0, DXGI_FORMAT_R11G11B10_FLOAT, grid, |x, _| sample(if x < 4 { 0 } else { 2 }));
    s.prepare(&camera(0.0, [0.0; 3], 1.5, [0.0; 2]), None, &TOLD, Scale::Is(1.0), 0);
    let light = read::<8>(&s.gpu, &s.ours.light, DXGI_FORMAT_R16G16B16A16_FLOAT);
    let row: Vec<f32> = (6..12).map(|x| halves(light(x, 4))[0]).collect();
    assert_eq!(row, [1.0, 1.0, 1.0, 4.0, 4.0, 4.0]);
    // (Left out, and so are those of the nearest cells: the engine's. Where only its own is, the nearest one's.)
    assert_eq!(halves(light(3, 12)), [8.0, 8.0, 8.0, 65504.0]);
    assert_eq!(halves(light(3, 10)), [1.0, 1.0, 1.0, 10.0]);
    assert!(s.gpu.complaints().is_empty(), "{:?}", s.gpu.complaints());
}

#[test]
fn what_was_hidden_gets_no_past_of_another_surface() {
    let s = Scene::new(SIZE);
    // Something at 2 stood before columns 8 to 15, and column 20 came a little closer by itself.
    fill(&s.gpu, &s.ours.depth[0], 0, DXGI_FORMAT_R32_TYPELESS, SIZE, |x, _| (if (8..16).contains(&x) { -2.0f32 } else if x == 20 { -9.1 } else { -9.0 }).to_le_bytes());
    // The camera went one ahead.
    let (before, now) = (camera(0.0, [0.0; 3], 1.5, [0.0; 2]), camera(0.0, [0.0, 0.0, -1.0], 1.5, [0.0; 2]));
    s.prepare(&now, Some(&before), &TOLD, Scale::Is(1.0), 1);
    let motion = read::<8>(&s.gpu, &s.ours.motion, DXGI_FORMAT_R16G16B16A16_FLOAT);
    let farther = |x| halves(motion(x, 7))[2];
    for (x, want) in [(3, -1.0f32), (10, -1.0), (20, -1.1), (25, -1.0)] {
        assert!((farther(x) - want).abs() < 2e-3, "column {x}: {} and not {want}", farther(x));
    }
    // Two columns to the left, by vectors that have the jitter in them: it is taken out, and the place looked at has both.
    fill(&s.gpu, &s.of[1].resource, 0, DXGI_FORMAT_R16G16_FLOAT, SIZE, |_, _| [0, 0xc0, 0, 0]);
    fill(&s.gpu, &s.ours.depth[0], 0, DXGI_FORMAT_R32_TYPELESS, SIZE, |x, _| (-8.0 - 0.01 * x as f32).to_le_bytes());
    let (before, now) = (camera(0.0, [0.0; 3], 1.5, [0.25, 0.0]), camera(0.0, [0.0; 3], 1.5, [-0.25, 0.0]));
    s.prepare(&now, Some(&before), &Told { to_uv: [1.0 / 32.0, 1.0 / 16.0], jittered: true, ..TOLD }, Scale::Is(1.0), 1);
    let motion = halves(read::<8>(&s.gpu, &s.ours.motion, DXGI_FORMAT_R16G16B16A16_FLOAT)(20, 7));
    assert!((motion[0] + 2.5 / 32.0).abs() < 1e-4 && (motion[2] + 0.18).abs() < 2e-3, "{motion:?}");
    assert!(s.gpu.complaints().is_empty(), "{:?}", s.gpu.complaints());
}

#[test]
fn what_it_made_goes_where_the_engine_shades_from() {
    let s = Scene::new(SIZE);
    let scales = committed(&s.gpu.device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_FLAG_NONE);
    s.gpu.write_buffer(&scales, 0, &[4f32.to_le_bytes(), 0.5f32.to_le_bytes()].concat());
    // SAFETY: a plain question.
    let at = unsafe { scales.GetGPUVirtualAddress() };
    // (Column 9 is no number.)
    fill(&s.gpu, &s.ours.output, 0, DXGI_FORMAT_R16G16B16A16_FLOAT, SIZE, |x, _| if x == 9 { [0xff; 8] } else { halved([1.0, 0.5, 0.0, 1.0]) });
    for (scale, by) in [(Scale::At(at), 2.0), (Scale::Is(0.25), 0.25), (Scale::Is(f32::NAN), 1.0)] {
        fill(&s.gpu, &s.of[6].resource, 0, DXGI_FORMAT_R32_UINT, SIZE, |_, _| lit(3));
        let mut passes = Passes::make(&s.gpu.device).unwrap();
        s.gpu.run(|list| put(&s.gpu.device, list, &mut passes.put, &s.engine(), &s.ours, scale));
        let now = read::<4>(&s.gpu, &s.of[6].resource, DXGI_FORMAT_R32_UINT);
        assert_eq!(bright(now(4, 4)), by);
        let green = u32::from_le_bytes(now(4, 4)) >> 9 & 511;
        assert_eq!(green, 128);
        // No number, what takes none, and what is of the other kind: the engine's.
        assert_eq!([now(9, 4), now(4, 14), now(4, 15)], [lit(3); 3]);
    }
    assert!(s.gpu.complaints().is_empty(), "{:?}", s.gpu.complaints());
}

#[test]
fn the_library_is_given_reflections_and_told_when_to_begin_anew() {
    let s = Scene::new(SIZE);
    let denoiser = Denoiser { api: &LOOKS, context: Mutex::new(8 as *mut c_void), max: SIZE };
    let (before, now) = (camera(0.0, [1.0, 2.0, 3.0], 1.5, [0.0; 2]), camera(0.0, [1.5, 2.0, 2.0], 1.5, [0.25, -0.125]));
    let run = |before: Option<&View>, index| {
        let mut done = Ok(());
        s.gpu.run(|list| done = regenerate(list, &denoiser, &s.ours, 0, &now, before, [0.1, 1000.0], index));
        done
    };
    assert_eq!([run(None, 0), run(Some(&before), 1), run(Some(&before), 99)], [Ok(()), Ok(()), Err(1)]);
    let given = std::mem::take(&mut *held(&GIVEN));
    let of = |flags, index, delta| (0x0005_0041, 0x0005_0048, flags, index, delta, [0.25, -0.125], [true, false]);
    assert_eq!(given, [of(3, 0, [0.0; 3]), of(2, 1, [-0.5, 0.0, 1.0]), of(2, 99, [-0.5, 0.0, 1.0])]);
    assert!(s.gpu.complaints().is_empty(), "{:?}", s.gpu.complaints());
}

#[test]
fn textures_that_do_not_belong_together_are_left_alone() {
    let s = Scene::new(SIZE);
    assert_eq!(s.engine().fits(), Ok(true));
    let coarse = Scene::on(s.gpu.clone(), SIZE.map(|v| v / 2), None);
    assert_eq!(coarse.engine().fits(), Ok(false));
    assert!(Engine { far: &s.of[3], ..coarse.engine() }.fits().is_err_and(|why| why.contains("rays of [16, 8]")));
    assert!(Engine { lit: &s.of[5], ..s.engine() }.fits().is_err_and(|why| why.contains("formats")));
    assert!(Engine { takes: &s.of[1], ..s.engine() }.fits().is_err_and(|why| why.contains("formats")));
    assert!(Engine { depth: &coarse.of[5], ..s.engine() }.fits().is_err_and(|why| why.contains("depth of [16, 8]")));
}
