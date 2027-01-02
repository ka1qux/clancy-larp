//! Traced light ([`super::super::super::super::pt`]) on the card, through structures built as the title describes them: a wall two metres before the eye, a sheet
//! between the two over the left half of the picture, and another far behind the eye over the right.
use super::super::super::super::views::lines::OF_FILES;
use super::super::super::super::{passes, pt};
use super::*;

const SIZE: [u32; 2] = [32, 32];
const CORNERS: u64 = HIGH + 0x5000;
const CACHE: u64 = HIGH + 0x6000;
const CLOUDS: u64 = HIGH + 0x7000;
const RECORDS: u64 = HIGH + 0x8000;
/// Places of the title's heap.
const PICTURE: u32 = 901;
const CONSTANTS_AT: u32 = 902;
const TABLE_AT: u32 = 903;
const LIGHT_AT: u32 = 904;
const DEPTHS_AT: u32 = 905;
const EXPOSURE_AT: u32 = 906;
const CORNERS_AT: u32 = 907;

impl Scene {
    /// A structure of one triangle, and one of instances with it. Opaque, or cut out by its picture.
    fn sheet(&mut self, n: u64, corners: [[f32; 3]; 3], opaque: bool) -> u64 {
        let at = CORNERS + 0x40 * n;
        self.d.write(at, &corners.iter().flatten().map(|f| f.to_bits()).collect::<Vec<_>>());
        let mut geometry = self.geometry([0, 6], [0, 3], 0, 0, at, 12);
        geometry[0] = u64::from(opaque) << 32;
        let (record, to) = self.record(4, &[geometry], 0);
        // SAFETY: a record of the test's.
        unsafe { self.d.rec.build(&[record], &[to], &[0]) };
        let top = self.top(&[(0.0, 0, to)]);
        self.d.rec.end();
        top
    }

    /// The title writes a view into a place of its heap.
    fn writes(&mut self, place: u32, resource: usize, desc: [u32; 10]) -> u64 {
        let record = self.d.record(place);
        put(record, records::of_object(false, Name::of(resource), Some(&desc), records::NOWHERE).expect("a view"));
        // SAFETY: a record of the test's heap.
        unsafe { self.d.r.views.record(place, record as u64) };
        record as u64
    }

    /// A view of `bytes` bytes at an address: raw, or of numbers.
    fn shows(&mut self, place: u32, at: u64, bytes: u32, raw: bool) -> u64 {
        let base = at & !0xffff;
        let first = ((at - base) / 4) as u32;
        self.writes(place, api::buffer(base, 65536), [if raw { 39 } else { 42 }, 1, 0x1688, 0, first, 0, bytes / 4, 0, raw.into(), 0])
    }

    /// A picture of the title's of eight texels each way: `texel` says each by its column.
    fn picture(&mut self, place: u32, texel: impl Fn(usize) -> [u8; 8]) {
        let object = api::plain([3, 0, 0, 0, 8, 0, 8, 1 | 1 << 16, 10, 1, 0, 0, TARGET, 0u32], 0);
        let tex = self.d.r.texture(object, true).expect("a texture");
        self.writes(place, object, [10, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]);
        filled(&self.d.gpu, &tex.resource, DXGI_FORMAT_R16G16B16A16_FLOAT, [8, 8], |x| texel(x).to_vec());
    }
}

/// Fills a texture that is at home, each texel by its column.
fn filled(gpu: &Gpu, texture: &ID3D12Resource, format: DXGI_FORMAT, size: [u32; 2], texel: impl Fn(usize) -> Vec<u8>) {
    let rows = super::super::super::super::testgpu::committed(&gpu.device, D3D12_HEAP_TYPE_UPLOAD, 256 * u64::from(size[1]), D3D12_RESOURCE_FLAG_NONE);
    let mut bytes = vec![0u8; 256 * size[1] as usize];
    for row in bytes.chunks_mut(256) {
        for x in 0..size[0] as usize {
            let one = texel(x);
            row[x * one.len()..][..one.len()].copy_from_slice(&one);
        }
    }
    let mut to = std::ptr::null_mut();
    // SAFETY: as many bytes as the buffer has.
    unsafe {
        rows.Map(0, None, Some(&mut to)).unwrap();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
    }
    gpu.copy_rows(texture, &rows, format, size, 256, true);
}

fn made(gpu: &Gpu, format: DXGI_FORMAT, texel: &[u8]) -> ID3D12Resource {
    let t = passes::texture(&gpu.device, SIZE, format).unwrap();
    filled(gpu, &t, format, SIZE, |_| texel.to_vec());
    t
}

fn half(bits: u16) -> f32 {
    let (exponent, rest) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023) / 1024.0);
    let size = if exponent == 0 { rest * 2f32.powi(-14) } else { (1.0 + rest) * 2f32.powi(exponent - 15) };
    if bits >> 15 == 1 { -size } else { size }
}

#[test]
fn light_is_traced_through_the_titles_structures() {
    let Some(mut s) = Scene::new() else { return };
    let gpu = s.d.gpu.clone();
    let root = std::f32::consts::FRAC_1_SQRT_2;
    // The sheet before the eye, cut out by a picture along the height; the same a metre before the wall; the one behind, turned away from the sun.
    let sheet = |y: f32| [[0.0, y, -100.0], [-100.0, y, 0.0], [0.0, y, 100.0]];
    let cut = s.sheet(0, sheet(0.0), false);
    let whole = s.sheet(1, sheet(1.0), true);
    let behind = [[0.5, -30.0, -100.0], [100.0, -30.0, 32.0], [0.5, -30.0, 200.0]];
    let far = [s.sheet(2, behind, true), s.sheet(3, [behind[0], behind[2], behind[1]], true)];

    // What the title says of the geometry that is cut out: where its picture lies on it, and that nothing is there below a half.
    let alpha = |x: usize| if x < 4 { [0, 0, 0, 0, 0, 0, 0, 0] } else { [0, 60, 0, 60, 0, 60, 0, 60] };
    s.picture(PICTURE, alpha);
    let uv = |z: f32| [(0.5 + 0.25 * (z - 2.0)).to_bits(), 0];
    let (head, [a, b, c]) = ([0, 0, 0, 0x842], [uv(-100.0), uv(0.0), uv(100.0)]);
    // (Eight bytes into what a view may begin at.)
    s.d.write(RECORDS + 0x208, &[head.as_slice(), &a, &b, &c].concat());
    s.shows(CORNERS_AT, RECORDS + 0x208, 40, true);
    let mut record = [0u32; 29];
    (record[0], record[4], record[13], record[21]) = (3, CORNERS_AT, PICTURE, 0.5f32.to_bits());
    (record[17], record[18]) = (1f32.to_bits(), 1f32.to_bits());
    s.d.write(RECORDS, &record);

    // Clouds that leave a quarter of the sun, wherever their picture does not reach.
    let mut clouds = [0u32; 150];
    clouds[145] = 0.25f32.to_bits();
    s.d.write(CLOUDS, &clouds);
    let mut lies = [0u32; 144];
    lies[135] = 5f32.to_bits();
    s.d.write(CLOUDS + 0x400, &lies);

    // The cache: one probe that sees everything, as bright from all sides, and an exposure.
    let mut cache = [0u32; 461];
    (cache[355], cache[356], cache[359], cache[460]) = (1, 1, 5f32.to_bits(), 1);
    s.d.write(CACHE + 8, &cache);
    s.d.write(CACHE + 0x800, &[0]);
    s.d.write(CACHE + 0x900, &[0x4c00_4c00, 0x4c00]);
    s.d.write(CACHE + 0xa00, &[0, 128f32.to_bits(), 1f32.to_bits(), 0]);
    s.shows(CONSTANTS_AT, CACHE + 8, 1844, true);
    s.shows(TABLE_AT, CACHE + 0x800, 4, false);
    s.shows(LIGHT_AT, CACHE + 0x900, 56, true);
    let exposure = s.shows(EXPOSURE_AT, CACHE + 0xa00, 16, true);
    s.picture(DEPTHS_AT, |_| [0x40, 0x56, 0, 0, 0, 0, 0, 0]);

    let camera = pt::Camera { matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]], near: 0.1, far: 1e31, fov: 53.130_1, aspect: 1.0 };
    let bare = || pt::Trial { tops: [cut, far[0]], camera, size: SIZE, to_sun: [0.0, -root, root], hits: None, exposure: None, cache: [0; 4], clouds: None };
    let lit = pt::Trial { hits: Some((RECORDS, 1)), clouds: Some(([CLOUDS, CLOUDS + 0x400], PICTURE)), ..bare() };
    let depth = made(&gpu, DXGI_FORMAT_R32_FLOAT, &0.05f32.to_le_bytes());
    let surfaces = made(&gpu, DXGI_FORMAT_R8G8B8A8_UNORM, &[0, 0, 8, 0]);
    let wall = [(&depth, DXGI_FORMAT_R32_FLOAT), (&surfaces, DXGI_FORMAT_R8G8B8A8_UNORM)];
    let r = s.d.r.clone();
    let traced = |t: &pt::Trial, lane: usize, [a, b]: [passes::Seen<'_>; 2], stock: &[u8]| {
        let format = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R16_FLOAT][lane];
        let stock = made(&gpu, format, stock);
        // (A guide is filled in place.)
        let other = made(&gpu, format, &[0; 8][..stock_bytes(lane)]);
        let out = if lane == 2 { &stock } else { &other };
        gpu.run(|list| t.trace(&r, list, lane, [a, b, (&stock, format)], out).unwrap());
        let back = super::super::super::super::testgpu::committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, 256 * 32, D3D12_RESOURCE_FLAG_NONE);
        gpu.copy_rows(out, &back, format, SIZE, 256, false);
        let bytes = gpu.read_buffer(&back, 0, 256 * 32);
        move |x: usize, y: usize| match lane {
            1 => f32::from(bytes[256 * y + x]) / 255.0,
            _ => half(u16::from_le_bytes([bytes[256 * y + x * stock_bytes(lane)], bytes[256 * y + x * stock_bytes(lane) + 1]])),
        }
    };
    let close = |a: f32, b: f32, by: f32| assert!((a - b).abs() <= by, "{a} and not {b}");

    // The sun. Without the clouds the title's own mask stays, and so it does where a picture cuts something out that somebody may be drawing into.
    let stays = 200.0 / 255.0;
    let mask = traced(&bare(), 1, wall, &[200]);
    (0..32).for_each(|i| close(mask(i, 31 - i), stays, 0.01));
    let mask = traced(&lit, 1, wall, &[200]);
    close(mask(6, 5), stays, 0.01);
    close(mask(19, 5), 0.5, 0.01);
    OF_FILES.set(PICTURE);
    // (It is looked at again once it is written again.)
    s.picture(PICTURE, alpha);
    let masks = far.map(|f| traced(&pt::Trial { tops: [cut, f], hits: lit.hits, clouds: lit.clouds, ..bare() }, 1, wall, &[200]));
    for mask in &masks {
        // Left of the middle: in the sheet's shadow above, through its hole below.
        for x in [1, 6, 12] {
            [1, 5, 11].into_iter().for_each(|y| close(mask(x, y), 0.0, 0.01));
            [20, 26, 30].into_iter().for_each(|y| close(mask(x, y), 0.5, 0.01));
        }
        // Right of it nothing is near.
        [3, 16, 28].into_iter().for_each(|y| close(mask(19, y), 0.5, 0.01));
    }
    // The far one shades what is right of it, from the side the title has for that alone.
    let mut shaded = masks.iter().map(|mask| mask(29, 16)).collect::<Vec<_>>();
    shaded.sort_by(f32::total_cmp);
    close(shaded[0], 0.0, 0.01);
    close(shaded[1], 0.5, 0.01);
    // A geometry nothing is known of leaves the title's mask there.
    let unknown = traced(&pt::Trial { hits: None, clouds: lit.clouds, ..bare() }, 1, wall, &[200]);
    close(unknown(5, 5), stays, 0.01);

    // Contact shadows: darker where the sheet is a metre away, and the title's light where nothing is; then with what the sheet gives back.
    let stock = [0u8, 36, 0, 36, 0, 36, 0, 60];
    let near = |cache, exposure| pt::Trial { tops: [whole, far[0]], cache, exposure, ..bare() };
    let mean = |p: &dyn Fn(usize, usize) -> f32, from: usize| (0..64).map(|i| p(from + i % 8, 4 + 3 * (i / 8))).sum::<f32>() / 64.0;
    let contact = traced(&near([0; 4], None), 0, wall, &stock);
    let dark = 1.0 / 64.0;
    assert!(mean(&contact, 0) < 0.99 * dark && mean(&contact, 0) > 0.6 * dark, "{}", mean(&contact, 0) / dark);
    close(contact(31, 16) / dark, 1.0, 0.01);
    let bounced = traced(&near([CONSTANTS_AT, TABLE_AT, LIGHT_AT, DEPTHS_AT], Some((exposure, 12))), 0, wall, &stock);
    assert!(mean(&bounced, 0) > 1.5 * dark, "{}", mean(&bounced, 0) / dark);

    // Mirrored rays: back to the sheet, which is seen from its other side or not at all; where the title has a distance, it stays.
    let smooth = made(&gpu, DXGI_FORMAT_R16G16B16A16_FLOAT, &[0, 0, 0, 0xbc, 0, 0, 0, 0x2c]);
    let wall = [wall[0], (&smooth, DXGI_FORMAT_R16G16B16A16_FLOAT)];
    let ahead = [whole, { s.sheet(4, { let [a, b, c] = sheet(1.0); [a, c, b] }, true) }];
    let mut went = ahead.map(|top| traced(&pt::Trial { tops: [top, far[0]], ..bare() }, 2, wall, &[0, 0])(4, 16));
    went.sort_by(f32::total_cmp);
    // (A metre to the sheet, at a slant, from a little before the wall.)
    close(went[0], 1.045, 0.01);
    close(went[1], 65504.0, 0.0);
    let kept = traced(&near([0; 4], None), 2, wall, &[0, 0x40]);
    close(kept(4, 16), 2.0, 0.0);
    s.d.rec.segment();
    s.d.quiet();
}

fn stock_bytes(lane: usize) -> usize {
    [8, 1, 2][lane]
}

/// The title's picture goes over as it is, where nothing was traced and its format is another.
#[test]
fn the_titles_own_light_goes_over_as_it_is() {
    let Some(gpu) = Gpu::get() else { return };
    let from = made(&gpu, DXGI_FORMAT_R16G16B16A16_FLOAT, &[0, 60, 0, 64, 0, 56, 0, 60]);
    let to = made(&gpu, DXGI_FORMAT_R16G16B16A16_FLOAT, &[0; 8]);
    let mut pass = passes::Pass::new(&gpu.device, include_bytes!("../../shaders/pt/pt_stock.dxil"), 1, 1, 1).unwrap();
    gpu.run(|list| {
        use passes::{Is, turn};
        turn(list, &from, Is::Home, Is::Read);
        turn(list, &to, Is::Home, Is::Written);
        pass.run(&gpu.device, list, &[0], &[Some((&from, DXGI_FORMAT_R16G16B16A16_FLOAT))], &[(&to, DXGI_FORMAT_R16G16B16A16_FLOAT)], [4, 4]);
        turn(list, &to, Is::Written, Is::Home);
    });
    let back = super::super::super::super::testgpu::committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, 256 * 32, D3D12_RESOURCE_FLAG_NONE);
    gpu.copy_rows(&to, &back, DXGI_FORMAT_R16G16B16A16_FLOAT, SIZE, 256, false);
    let bytes = gpu.read_buffer(&back, 0, 256 * 32);
    assert!((0..32).all(|y| bytes[256 * y..][..256].chunks(8).all(|texel| texel == [0, 60, 0, 64, 0, 56, 0, 60])));
    assert_eq!(gpu.complaints(), [""; 0]);
}
