//! Where the title has what path tracing uses, and the bytes that must stand there. An address in the program's data is checked by an instruction
//! that names it: if any differs, nothing is changed.

/// Which of the sixteen buffers of hit records the frame has: `(ring) -> u32`.
pub(super) const RING_INDEX: usize = 0x4e6cf90;
/// Which part of the scene for rays is the far one: `() -> u8`.
pub(super) const SELECTOR_GETTER: usize = 0x5154180;
/// Whether a part of it was built: `(scene, part) -> u8`.
pub(super) const VALID_PARTITION: usize = 0x4fd8570;
/// The buffer with the exposure: `() -> buffer`.
pub(super) const EXPOSURE: usize = 0x50ccad0;
/// The view of the indirect light: `() -> view`.
pub(super) const INDIRECT_VIEW: usize = 0x55beea0;
/// Binds the sun's mask for the lighting: `()`.
pub(super) const SUN_BIND: usize = 0x1d9830;
/// Binds a texture by its key: `(key, texture)`.
pub(super) const BIND_TEXTURE: usize = 0x4e2f6f0;
/// The sun's mask as a target: `() -> target`.
pub(super) const SUN_TARGET: usize = 0x3293020;
/// Fills in what a target is to be: `(16 bytes, format, width, height, 1, 0, 0xff, 1, 1)`.
pub(super) const INIT_DESC: usize = 0x501f4a0;
/// Makes a target by that, in place of an old one: `(0, &0, old, desc, ..) -> target`.
pub(super) const CREATE_TARGET: usize = 0x1647940;
/// Lets go of one: `(target)`.
pub(super) const RELEASE_TARGET: usize = 0x529c130;
/// The lighting's last preparation: `()`.
pub(super) const LIGHTING: usize = 0x35db660;
/// Makes the targets the surfaces are drawn into: `(how)`.
pub(super) const CREATE_GUIDES: usize = 0x5706610;
/// Lets go of them: `()`.
pub(super) const DESTROY_GUIDES: usize = 0x355cbe0;
/// Has a texture go to another use: `(context, 0, texture, range, use)`.
pub(super) const TRANSITION: usize = 0x4dbce00;
/// Puts the uses that wait into the list: `(context's graphics block)`.
pub(super) const FLUSH: usize = 0x4e34020;
/// Takes a list for a context that has none: `(the same)`.
pub(super) const TAKE_LIST: usize = 0x188430;
/// By how much the frame's picture is moved, last thing for the upscaler: `(upscaler, [2x, -2y])`.
pub(super) const CLIP_JITTER: usize = 0x6e3250;

/// The buffers with a record for each geometry a ray can hit.
pub(super) const HIT_RING: usize = 0x8406368;
pub(super) const MAIN_SCENE: usize = 0x8527dc8;
pub(super) const SELECTOR: usize = 0x8527e02;
/// The brightest light's direction, strength and colour, and where the sun is.
pub(super) const DIRECTION: usize = 0x8617f90;
pub(super) const STRENGTH: usize = 0x8617fa0;
pub(super) const TINT: usize = 0x8617fb0;
pub(super) const SUN: usize = 0x8617e50;
/// Whether the title traces indirect light, which of its two pictures is the frame's, and those two with their views.
pub(super) const GI_ENABLED: usize = 0x876a0d8;
pub(super) const PARITY: usize = 0x876a128;
pub(super) const GI_VALID: usize = 0x876a180;
pub(super) const DIFFUSE: usize = 0x876a1f0;
pub(super) const DIFFUSE_SRV: usize = 0x876a210;
/// The sun's mask, and the key it is bound by.
pub(super) const SUN_TEXTURE: usize = 0x84dcc30;
pub(super) const SUN_KEY: usize = 0x8fcf874;
pub(super) const NORMAL: usize = 0x9188b48;
pub(super) const DEPTH: usize = 0x7665bc0;
/// How many textures have a state that is followed.
pub(super) const TRACKED: usize = 0xa943ab8;
/// Two frames' cameras; which of them is recorded, and which is rendered.
pub(super) const VIEWPORTS: usize = 0xa94bbb0;
pub(super) const RECORDED: usize = 0xa210d10;
pub(super) const RENDERED: usize = 0xa210d14;
pub(super) const VIEWPORT_STRIDE: usize = 0x730;

/// Fills the scene for rays: `(scene)`; its only call.
pub(super) const INSERT: usize = 0x326_1fd0;

type Guard = (usize, &'static [u8]);

/// An instruction at `at` that names `target` with its last four bytes, but for `trailing` ones behind them.
const fn names(at: usize, code: &'static [u8], target: usize, trailing: usize) -> Guard {
    let i = code.len() - trailing - 4;
    let by = i32::from_le_bytes([code[i], code[i + 1], code[i + 2], code[i + 3]]);
    assert!((at + code.len()).wrapping_add_signed(by as isize) == target);
    (at, code)
}

#[rustfmt::skip]
pub(super) const GUARDS: &[Guard] = &[
    (RING_INDEX, b"\x56\x57\x48\x83\xec\x28\x8b\x05\x90\xbb\xf9\x01"),
    (VALID_PARTITION, b"\x48\x8b\x41\x08\x89\xd2\x48\x83\x3c\xd0\x00\x0f\x85\x0f\x00\x00\x00"),
    (EXPOSURE, b"\x48\x63\x05\x4d\xac\x69\x03\x48\x8d\x0d\x12\xaa\x69\x03"),
    (BIND_TEXTURE, b"\x41\x57\x41\x56\x56\x57\x53\x48\x83\xec\x20\x48\x89\xd7"),
    (SUN_TARGET, b"\x48\x8b\x05\x09\x9c\x24\x05\xc3"),
    (INIT_DESC, b"\x56\x53\x44\x0f\xb7\x5c\x24\x50\x8a\x44\x24\x40"),
    (CREATE_TARGET, b"\x41\x57\x41\x56\x41\x55\x41\x54\x56\x57\x55\x53"),
    (RELEASE_TARGET, b"\x56\x48\x83\xec\x20\x66\xbe\xff\xff\x66\xf0\x0f\xc1\x71\x10"),
    (LIGHTING, b"\x41\x56\x56\x57\x53\x48\x83\xec\x48\x8b\x05\xbd\xd4\x82\x03"),
    (CREATE_GUIDES, b"\x41\x57\x41\x56\x41\x54\x56\x57\x55\x53\x48\x81\xec\xc0\x00\x00\x00"),
    (DESTROY_GUIDES, b"\x48\x83\xec\x28\x48\x8b\x0d\x75\xd1\x20\x05\xe8\x70\xbc\x61\xfe"),
    (TRANSITION, b"\x41\x57\x41\x56\x41\x55\x41\x54\x56\x57\x55\x53"),
    (FLUSH, b"\x83\xb9\xa0\xb1\x01\x00\x00\x0f\x85\xb3\xe0\x1f\xfb"),
    (TAKE_LIST, b"\x41\x56\x56\x57\x53\x48\x83\xec\x28\x4c\x8b\x71\x08"),
    (CLIP_JITTER, b"\x56\x57\x53\x48\x83\xec\x20\x8b\x05\xcf\x58\x72\x06"),
    (0x16f0426, b"\x48\x8b\x3d\x3b\x5f\xd1\x06\x48\x89\xf9"),
    names(0x16f0430, b"\xe8\x5b\xcb\x77\x03", RING_INDEX, 0),
    (0x16f0435, b"\x89\xc0\x4c\x8b\x04\xc7"),
    (0x5154180, b"\x0f\xb6\x05\x7b\x3c\x3d\x03\xc3"),
    (0x5339370, b"\xc5\xf8\x28\x05\x18\xec\x2d\x03\xc5\xf8\x29\x01\xc3"),
    (0x55beea0, b"\x80\x3d\x31\xb2\x1a\x03\x01\x75\x34\x80\x3d\xd0\xb2\x1a\x03\x01\x75\x2b\x8b\x0d\x70\xb2\x1a\x03\xb8\x01\x00\x00\x00\x48\x8d\x15\x2c\xb3\x1a\x03\x48\x29\xc8\x48\x83\x3c\xc2\x00\x74\x1c\x48\x8d\x0d\x3b\xb3\x1a\x03\x48\x8d\x04\xc1\x48\x8b\x00\xc3"),
    (0x1d9830, b"\x48\x8b\x05\xf9\x33\x30\x08\x48\x8b\x48\x08\xe9\x00\x00\x00\x00\x48\x89\xca\x0f\xb7\x0d\x2a\x60\xdf\x08\xe9\xa1\x5e\xc5\x04"),
    (0x28ef268, b"\x0f\xb6\x86\x47\x01\x00\x00"),
    (0x28ef638, b"\xc5\xfa\x11\x84\x99\x18\x01\x00\x00\xc5\xfa\x11\x8c\x99\x20\x01\x00\x00\xc5\xf2\x59\x0d\xb2\x01\x86\x03\xc5\xfa\x58\xc0\x48\x8d\x54\x24\x30\xc5\xfa\x11\x02\xc5\xfa\x11\x4a\x04"),
    names(0x16f0426, b"\x48\x8b\x3d\x3b\x5f\xd1\x06", HIT_RING, 0),
    names(0x27fed6, b"\x48\x8b\x0d\xeb\x7e\x2a\x08", MAIN_SCENE, 0),
    names(0x5154180, b"\x0f\xb6\x05\x7b\x3c\x3d\x03", SELECTOR, 0),
    names(0x5339370, b"\xc5\xf8\x28\x05\x18\xec\x2d\x03", DIRECTION, 0),
    names(0x5339350, b"\xc5\xfa\x10\x05\x48\xec\x2d\x03", STRENGTH, 0),
    names(0xa956e0, b"\xc5\xf8\x28\x05\xc8\x28\xb8\x07", TINT, 0),
    names(0x668bb0, b"\xc5\xf8\x28\x05\x98\xf2\xfa\x07", SUN, 0),
    names(0x55beea0, b"\x80\x3d\x31\xb2\x1a\x03\x01", GI_ENABLED, 1),
    names(0x55beeb2, b"\x8b\x0d\x70\xb2\x1a\x03", PARITY, 0),
    names(0x55beea9, b"\x80\x3d\xd0\xb2\x1a\x03\x01", GI_VALID, 1),
    names(0x55beebd, b"\x48\x8d\x15\x2c\xb3\x1a\x03", DIFFUSE, 0),
    names(0x55beece, b"\x48\x8d\x0d\x3b\xb3\x1a\x03", DIFFUSE_SRV, 0),
    names(0x1d9830, b"\x48\x8b\x05\xf9\x33\x30\x08", SUN_TEXTURE, 0),
    names(0x1d9843, b"\x0f\xb7\x0d\x2a\x60\xdf\x08", SUN_KEY, 0),
    names(0x1d9925, b"\x48\x8b\x15\x1c\xf2\xfa\x08", NORMAL, 0),
    names(0x1edbb9c, b"\x4c\x8b\x05\x1d\xa0\x78\x05", DEPTH, 0),
    names(0x16f0447, b"\x66\x3b\x05\x6a\x36\x25\x09", TRACKED, 0),
    names(0x4f9046c, b"\x4c\x8d\x35\x3d\xb7\x9b\x05", VIEWPORTS, 0),
    names(0x28ef56d, b"\x48\x63\x1d\x9c\x17\x92\x07", RECORDED, 0),
    names(0x38430, b"\x48\x63\x05\xdd\x88\x1d\x0a", RENDERED, 0),
    (INSERT, b"\x41\x57\x41\x56\x41\x55\x41\x54\x56\x57\x55\x53\x48\x81\xec\xf8"),
];
