//! The title's menus on a screen wider than 16:9 (`ultrawide_menus`,
//! `CLANCY_UW_MENUS`, on by default; build 1.0.2.1, Series X profile).
//!
//! The title lays its whole interface out on one stage, 3840x2160 for every
//! screen it was made for. On a wider output the layer gives it a stage of
//! the output's own shape, 2160 high (`clancy_gpu::hud_layout::
//! wide_menus_stage`, placed by `crate::hud_virtual::install`): the title
//! then lays the pause menu, the map, the phone, the shops and the HUD out
//! over the whole width itself, its text and buttons at their 4K size, and
//! the interface plane is spread over the output unstretched. On 16:9 there
//! is no stage of ours and nothing here is placed.
//!
//! Two kinds of its canvases do not follow a wider stage by themselves, and
//! get a hook each (both leave a 16:9 stage exactly as it was):
//!
//! - Full-screen canvases made for 3840x2160 and set to stretch to their
//!   viewport (the "load saved game?" bands and their like): stretched over
//!   a wider stage their text came out wider. Where the layout fetches such a
//!   canvas's design size, its design width is first made the viewport's
//!   shape (2160 x width / height): the stretch is then the same both ways
//!   and the band still spans the screen.
//! - The loading screens' art, Scaleform movies set to NoBorder (the stage
//!   zoomed until it covers the viewport): on a wider stage that cut off the
//!   top and the bottom of the picture. NoBorder is read as ShowAll (the
//!   whole 16:9 picture, centred) and such a movie is clipped to its 16:9
//!   middle (its layers reach past the picture, made to be cropped): the
//!   loading art looks as it does with the 16:9 stage.

use std::sync::atomic::{AtomicUsize, Ordering};

const RETAIL: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The stage for this run when the menus are to reach the screen edges: the
/// option on, an output of 1.85:1 or wider, build 1.0.2.1 and the Series X
/// profile (Series S lays its interface out on a plane of its own).
pub fn stage(hash: &str, series_s: bool, output: (u32, u32)) -> Option<(u32, u32)> {
    let stage = clancy_hle::modules::d3d12x::wide_menus_stage(output)?;
    if !clancy_hle::modules::d3d12x::wide_menus_asked() {
        tracing::info!("ultrawide menus: off (ultrawide_menus = off or CLANCY_UW_MENUS=0), the menus stay 16:9");
        return None;
    }
    if hash != RETAIL {
        clancy_hle::modules::d3d12x::wide_menus_left_out();
        tracing::info!("ultrawide menus: not game build 1.0.2.1, nothing placed; the menus stay 16:9");
        return None;
    }
    if series_s {
        clancy_hle::modules::d3d12x::wide_menus_left_out();
        tracing::info!("ultrawide menus: the Series S profile keeps its 16:9 menus");
        return None;
    }
    Some(stage)
}

/// Where the layout fetches a canvas's design size: `call` its getter, with
/// `rcx` the canvas, `rbx` its owner and `rdi` the viewport's size (two
/// floats).
const FIT_SITE: usize = 0x012a_5002;
const FIT_OLD: [u8; 5] = [0xe8, 0x49, 0x7d, 0x51, 0xff];
/// The design size getter (`[rcx+0x98]`, width and height, floats).
const DESIGN_GETTER: usize = 0x007b_cd50;

/// The entry of a Scaleform movie's view update (`rcx` the movie): `push rsi;
/// push rdi; push rbp; push rbx; sub rsp, 0xc8`.
const VIEW_UPDATE: usize = 0x013c_c090;
const VIEW_ENTRY: [u8; 11] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xc8, 0x00, 0x00, 0x00];
/// Its read of the movie's scale mode, `mov eax, [rsi+0xf0]`, before the
/// jump table over its four modes.
const SCALE_MODE_READ: usize = 0x013c_c16f;
const SCALE_MODE_OLD: [u8; 6] = [0x8b, 0x86, 0xf0, 0x00, 0x00, 0x00];

/// The movie's fields, as the view update reads them: its scale mode
/// (0 NoScale, 1 ShowAll, 2 ExactFit, 3 NoBorder) and its viewport (left,
/// top, width, height, then the scissor rectangle the same way, then the
/// flags, of which 4 is "use the scissor rectangle").
const MOVIE_SCALE_MODE: u32 = 0xf0;
const VIEWPORT_LEFT: u32 = 0xb0;
const VIEWPORT_TOP: u32 = 0xb4;
const VIEWPORT_WIDTH: u32 = 0xb8;
const VIEWPORT_HEIGHT: u32 = 0xbc;
const SCISSOR_LEFT: u32 = 0xc0;
const SCISSOR_TOP: u32 = 0xc4;
const SCISSOR_WIDTH: u32 = 0xc8;
const SCISSOR_HEIGHT: u32 = 0xcc;
const VIEWPORT_FLAGS: u32 = 0xd0;
const USE_SCISSOR: u8 = 4;
const NO_BORDER: u8 = 3;
const SHOW_ALL: u32 = 1;

/// The canvas's fit (`[owner+0xe8]`, its mode at `+0x1c`, 1 stretch), its
/// "has a design size of its own" byte (`+0x155`) and its design size
/// (`+0x98`).
const OWNER_FIT: u32 = 0xe8;
const FIT_MODE: u8 = 0x1c;
const FIT_STRETCH: u8 = 1;
const CANVAS_HAS_DESIGN: u32 = 0x155;
const CANVAS_DESIGN: u32 = 0x98;

/// Hooks placed (logged once at start).
static PLACED: AtomicUsize = AtomicUsize::new(0);

/// A little code with forward short jumps to labels.
struct Code {
    bytes: Vec<u8>,
    /// (where a short jump's displacement byte is, the label it goes to).
    jumps: Vec<(usize, &'static str)>,
    labels: Vec<(&'static str, usize)>,
    /// A 32-bit jump did not reach: the code is not made.
    out_of_reach: bool,
}

impl Code {
    fn new() -> Self {
        Code { bytes: Vec::new(), jumps: Vec::new(), labels: Vec::new(), out_of_reach: false }
    }

    fn put(&mut self, bytes: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(bytes);
        self
    }

    fn u32(&mut self, value: u32) -> &mut Self {
        self.put(&value.to_le_bytes())
    }

    /// A short conditional (or plain, `0xeb`) jump to `label`.
    fn short(&mut self, opcode: u8, label: &'static str) -> &mut Self {
        self.bytes.extend_from_slice(&[opcode, 0]);
        self.jumps.push((self.bytes.len() - 1, label));
        self
    }

    fn label(&mut self, label: &'static str) -> &mut Self {
        self.labels.push((label, self.bytes.len()));
        self
    }

    /// `call`/`jmp` (`opcode`) to `target`, with the code at `at`.
    fn far(&mut self, opcode: u8, at: usize, target: usize) -> &mut Self {
        let next = at + self.bytes.len() + 5;
        // `jump_stub` finds a page within 1.5 GiB of the site, so this
        // reaches the image; if it ever did not, no code is made and
        // `jump_stub` refuses the empty code, placing nothing.
        let displacement = i32::try_from(target as i64 - next as i64).unwrap_or_else(|_| {
            self.out_of_reach = true;
            0
        });
        self.bytes.push(opcode);
        self.u32(displacement as u32)
    }

    fn done(mut self) -> Vec<u8> {
        if self.out_of_reach {
            return Vec::new();
        }
        for (at, label) in std::mem::take(&mut self.jumps) {
            let to = self.labels.iter().find(|(name, _)| *name == label).map(|(_, to)| *to).expect("label");
            let displacement = i8::try_from(to as i64 - (at as i64 + 1)).expect("short jump in reach");
            self.bytes[at] = displacement as u8;
        }
        self.bytes
    }
}

/// The design size hook's code at `at`, entered by a jump from `site`
/// (`base + FIT_SITE`), the getter at `getter`. Uses rax and xmm0 to xmm2,
/// which the call it stands for leaves undefined.
fn fit_code(at: usize, site: usize, getter: usize) -> Vec<u8> {
    let design = (3840.0f32.to_bits() as u64) | (2160.0f32.to_bits() as u64) << 32;
    let mut c = Code::new();
    c.put(&[0x48, 0x8b, 0x83]).u32(OWNER_FIT) // mov rax, [rbx+0xe8]: the canvas's fit
        .put(&[0x48, 0x85, 0xc0]) // test rax, rax
        .short(0x74, "fetch") // je
        .put(&[0x83, 0x78, FIT_MODE, FIT_STRETCH]) // cmp dword [rax+0x1c], 1: stretch
        .short(0x75, "fetch")
        .put(&[0x80, 0xb9]).u32(CANVAS_HAS_DESIGN).put(&[0x00]) // cmp byte [rcx+0x155], 0
        .short(0x74, "fetch")
        .put(&[0x48, 0xb8]).put(&design.to_le_bytes()) // mov rax, (3840.0, 2160.0)
        .put(&[0x48, 0x39, 0x81]).u32(CANVAS_DESIGN) // cmp [rcx+0x98], rax: made for 3840x2160
        .short(0x75, "fetch")
        .put(&[0xc5, 0xfa, 0x10, 0x47, 0x04]) // vmovss xmm0, [rdi+4]: the viewport's height
        .put(&[0xc5, 0xf0, 0x57, 0xc9]) // vxorps xmm1, xmm1, xmm1
        .put(&[0xc5, 0xf8, 0x2e, 0xc1]) // vucomiss xmm0, xmm1
        .short(0x76, "fetch") // jbe: not above 0, or not a number
        .put(&[0xc5, 0xfa, 0x10, 0x91]).u32(CANVAS_DESIGN + 4) // vmovss xmm2, [rcx+0x9c]: 2160
        .put(&[0xc5, 0xea, 0x59, 0x17]) // vmulss xmm2, xmm2, [rdi]: x the viewport's width
        .put(&[0xc5, 0xea, 0x5e, 0xd0]) // vdivss xmm2, xmm2, xmm0: / its height
        .put(&[0xc5, 0xea, 0x5f, 0x91]).u32(CANVAS_DESIGN) // vmaxss xmm2, xmm2, [rcx+0x98]: never narrower
        .put(&[0xc5, 0xfa, 0x11, 0x91]).u32(CANVAS_DESIGN) // vmovss [rcx+0x98], xmm2
        .label("fetch");
    c.far(0xe8, at, getter) // call the getter, as the title did
        .far(0xe9, at, site + FIT_OLD.len()); // and back after its call
    c.done()
}

/// The view update's entry hook at `at`, from `entry` (`base +
/// VIEW_UPDATE`): a NoBorder movie whose viewport is wider than 16:9 is
/// clipped to the 16:9 middle of it. Keeps every register (rax and rdx on
/// the stack, r10 is free at a function's entry), then runs the entry's own
/// instructions and goes on after them.
fn view_code(at: usize, entry: usize) -> Vec<u8> {
    let mut c = Code::new();
    c.put(&[0x83, 0xb9]).u32(MOVIE_SCALE_MODE).put(&[NO_BORDER]) // cmp dword [rcx+0xf0], 3
        .short(0x75, "entry")
        .put(&[0x83, 0xb9]).u32(VIEWPORT_HEIGHT).put(&[0x00]) // cmp dword [rcx+0xbc], 0
        .short(0x7e, "entry") // jle
        .put(&[0x83, 0xb9]).u32(VIEWPORT_WIDTH).put(&[0x00]) // cmp dword [rcx+0xb8], 0
        .short(0x7e, "entry")
        .put(&[0x50, 0x52]) // push rax; push rdx
        .put(&[0x8b, 0x81]).u32(VIEWPORT_HEIGHT) // mov eax, [rcx+0xbc]
        .put(&[0x48, 0xc1, 0xe0, 0x04]) // shl rax, 4
        .put(&[0x31, 0xd2]) // xor edx, edx
        .put(&[0x41, 0xba, 0x09, 0x00, 0x00, 0x00]) // mov r10d, 9
        .put(&[0x49, 0xf7, 0xf2]) // div r10: eax = the 16:9 width of that height
        .put(&[0x5a]) // pop rdx
        .put(&[0x44, 0x8b, 0x91]).u32(VIEWPORT_WIDTH) // mov r10d, [rcx+0xb8]
        .put(&[0x44, 0x39, 0xd0]) // cmp eax, r10d
        .short(0x73, "kept") // jae: not wider than 16:9
        .put(&[0x41, 0x29, 0xc2]) // sub r10d, eax
        .put(&[0x41, 0xd1, 0xea]) // shr r10d, 1
        .put(&[0x44, 0x03, 0x91]).u32(VIEWPORT_LEFT) // add r10d, [rcx+0xb0]
        .put(&[0x44, 0x89, 0x91]).u32(SCISSOR_LEFT) // mov [rcx+0xc0], r10d
        .put(&[0x44, 0x8b, 0x91]).u32(VIEWPORT_TOP) // mov r10d, [rcx+0xb4]
        .put(&[0x44, 0x89, 0x91]).u32(SCISSOR_TOP) // mov [rcx+0xc4], r10d
        .put(&[0x89, 0x81]).u32(SCISSOR_WIDTH) // mov [rcx+0xc8], eax
        .put(&[0x44, 0x8b, 0x91]).u32(VIEWPORT_HEIGHT) // mov r10d, [rcx+0xbc]
        .put(&[0x44, 0x89, 0x91]).u32(SCISSOR_HEIGHT) // mov [rcx+0xcc], r10d
        .put(&[0x83, 0x89]).u32(VIEWPORT_FLAGS).put(&[USE_SCISSOR]) // or dword [rcx+0xd0], 4
        .label("kept")
        .put(&[0x58]) // pop rax
        .label("entry")
        .put(&VIEW_ENTRY);
    c.far(0xe9, at, entry + VIEW_ENTRY.len());
    c.done()
}

/// The scale mode read's hook at `at`, from `site` (`base +
/// SCALE_MODE_READ`): NoBorder read as ShowAll. The flags are set again by
/// the `cmp rax, 3` after it.
fn scale_mode_code(at: usize, site: usize) -> Vec<u8> {
    let mut c = Code::new();
    c.put(&SCALE_MODE_OLD) // mov eax, [rsi+0xf0]
        .put(&[0x83, 0xf8, NO_BORDER]) // cmp eax, 3
        .short(0x75, "read")
        .put(&[0xb8]).u32(SHOW_ALL) // mov eax, 1
        .label("read");
    c.far(0xe9, at, site + SCALE_MODE_OLD.len());
    c.done()
}

/// A jump to our code over `old` at `site`, which is checked first.
///
/// # Safety
/// The mapped, hash-checked title image, before its threads run.
unsafe fn place(site: usize, old: &[u8], build: impl Fn(usize) -> Vec<u8>) -> Result<(), String> {
    // SAFETY: the caller's promise; `jump_stub` compares `old` first.
    unsafe { clancy_loader::jump_stub(site, old, build) }.map(|_| ()).map_err(|e| format!("{e:?}"))
}

/// Puts `old` back over a hook this module placed at `site`.
///
/// # Safety
/// As [`place`]; `site` holds a hook of [`place`] over `old`.
unsafe fn take_back(site: usize, old: &[u8]) {
    // SAFETY: the caller's promise: mapped code of ours over `old.len()` bytes.
    let now = unsafe { std::slice::from_raw_parts(site as *const u8, old.len()) }.to_vec();
    // SAFETY: as above; `patch` compares what is there first.
    let _ = unsafe { clancy_loader::patch(site, &now, old) };
}

/// The two canvas hooks for a stage wider than 16:9 (the menus' wide stage,
/// or the experimental virtual HUD's screen-edge one). Each is checked
/// against the title's own bytes first; one that does not match is left out
/// with a line in the log.
///
/// # Safety
/// `base` is the mapped image of the hash-checked title (`hash`), and no
/// title thread runs yet.
pub unsafe fn install_canvas_hooks(hash: &str, base: usize) {
    if hash != RETAIL || !clancy_hle::modules::d3d12x::wide_menus_asked() {
        return;
    }
    let mut placed = 0;
    let fit_site = base + FIT_SITE;
    let getter = base + DESIGN_GETTER;
    // SAFETY: the caller's promise.
    match unsafe { place(fit_site, &FIT_OLD, |at| fit_code(at, fit_site, getter)) } {
        Ok(()) => placed += 1,
        Err(e) => tracing::warn!("ultrawide menus: the stretched canvases' hook not placed ({e}); their text stays wider"),
    }
    let read_site = base + SCALE_MODE_READ;
    let entry = base + VIEW_UPDATE;
    // SAFETY: the caller's promise.
    match unsafe { place(read_site, &SCALE_MODE_OLD, |at| scale_mode_code(at, read_site)) } {
        // The clip of the art to its 16:9 goes with it, or neither does.
        // SAFETY: the caller's promise.
        Ok(()) => match unsafe { place(entry, &VIEW_ENTRY, |at| view_code(at, entry)) } {
            Ok(()) => placed += 2,
            Err(e) => {
                // SAFETY: the hook placed just above, over these bytes.
                unsafe { take_back(read_site, &SCALE_MODE_OLD) };
                tracing::warn!("ultrawide menus: the loading art's clip not placed ({e}); the art fills the width");
            }
        },
        Err(e) => tracing::warn!("ultrawide menus: the loading art's hook not placed ({e}); the art fills the width"),
    }
    PLACED.store(placed, Ordering::Relaxed);
    tracing::info!(placed, "ultrawide menus: canvas hooks (stretched bands, loading art) placed");
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_x86::{Code as Op, Decoder, DecoderOptions, Instruction, Register};

    const BASE: usize = 0x1_4000_0000;
    /// A stub page near the image, as `jump_stub` finds one.
    const PAGE: usize = BASE + 0x0a00_0000;

    fn decode(code: &[u8], at: usize) -> Vec<Instruction> {
        let mut decoder = Decoder::with_ip(64, code, at as u64, DecoderOptions::NONE);
        let mut all = Vec::new();
        while decoder.can_decode() {
            let i = decoder.decode();
            assert!(!i.is_invalid(), "invalid at {:#x}", i.ip());
            all.push(i);
        }
        all
    }

    fn ops(code: &[Instruction]) -> Vec<Op> {
        code.iter().map(Instruction::code).collect()
    }

    /// Every short jump of the code lands on an instruction of it.
    fn jumps_land_inside(code: &[Instruction]) {
        let starts: Vec<u64> = code.iter().map(Instruction::ip).collect();
        for i in code.iter().filter(|i| i.is_jcc_short() || i.code() == Op::Jmp_rel8_64) {
            assert!(starts.contains(&i.near_branch_target()), "{:#x} -> {:#x}", i.ip(), i.near_branch_target());
            assert!(i.near_branch_target() > i.ip(), "forward only");
        }
    }

    #[test]
    fn the_title_bytes_are_what_the_hooks_replace() {
        // The call at the site goes to the design size getter.
        let next = FIT_SITE + FIT_OLD.len();
        let displacement = i32::from_le_bytes(FIT_OLD[1..].try_into().unwrap());
        assert_eq!(next as i64 + i64::from(displacement), DESIGN_GETTER as i64);
        let entry = decode(&VIEW_ENTRY, BASE + VIEW_UPDATE);
        assert_eq!(ops(&entry), [Op::Push_r64, Op::Push_r64, Op::Push_r64, Op::Push_r64, Op::Sub_rm64_imm32]);
        let read = decode(&SCALE_MODE_OLD, BASE + SCALE_MODE_READ);
        assert_eq!(ops(&read), [Op::Mov_r32_rm32]);
        assert_eq!((read[0].memory_base(), read[0].memory_displacement64()), (Register::RSI, 0xf0));
    }

    #[test]
    fn the_stretched_canvas_code_widens_only_a_4k_stretched_design_and_calls_the_getter() {
        let site = BASE + FIT_SITE;
        let getter = BASE + DESIGN_GETTER;
        let code = fit_code(PAGE, site, getter);
        assert_eq!(code.len(), fit_code(PAGE + 0x40, site, getter).len(), "one length wherever it goes");
        let all = decode(&code, PAGE);
        jumps_land_inside(&all);
        // Every check jumps to the getter's call, which the title made.
        let call = all.iter().find(|i| i.code() == Op::Call_rel32_64).unwrap();
        assert_eq!(call.near_branch_target(), getter as u64);
        for check in all.iter().filter(|i| i.is_jcc_short()) {
            assert_eq!(check.near_branch_target(), call.ip(), "{:#x}", check.ip());
        }
        let back = all.last().unwrap();
        assert_eq!(back.code(), Op::Jmp_rel32_64);
        assert_eq!(back.near_branch_target(), (site + 5) as u64);
        // What is read: the fit at [rbx+0xe8], stretch at +0x1c, the canvas's own design byte,
        // and the design written back only after the max with its width.
        assert_eq!((all[0].memory_base(), all[0].memory_displacement64()), (Register::RBX, 0xe8));
        let design = all.iter().find(|i| i.code() == Op::Mov_r64_imm64).unwrap();
        assert_eq!(design.immediate64(), 0x4507_0000_4570_0000, "(3840.0, 2160.0)");
        let max = all.iter().position(|i| i.code() == Op::VEX_Vmaxss_xmm_xmm_xmmm32).unwrap();
        let store = all.iter().position(|i| i.code() == Op::VEX_Vmovss_m32_xmm).unwrap();
        assert_eq!(store, max + 1);
        assert_eq!((all[store].memory_base(), all[store].memory_displacement64()), (Register::RCX, 0x98));
        assert_eq!(all.iter().filter(|i| i.code() == Op::VEX_Vmovss_m32_xmm).count(), 1, "one store");
        // Only rax and xmm0-xmm2 are written.
        for i in all.iter().filter(|i| i.op_count() > 0 && i.op_kind(0) == iced_x86::OpKind::Register) {
            assert!(
                matches!(i.op0_register(), Register::RAX | Register::XMM0 | Register::XMM1 | Register::XMM2),
                "{:?} at {:#x}",
                i.code(),
                i.ip()
            );
        }
    }

    /// The design width the hook leaves, worked out as its code does: the
    /// viewport's shape at the design's height, never narrower than before.
    fn widened(design: (f32, f32), viewport: (f32, f32)) -> f32 {
        if viewport.1.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return design.0;
        }
        let wide = design.1 * viewport.0 / viewport.1;
        if wide > design.0 { wide } else { design.0 }
    }

    #[test]
    fn a_stretched_band_keeps_its_shape_on_21_9_and_32_9_and_is_unchanged_on_16_9() {
        // 21:9 and 32:9 stages: the design takes the stage's shape, so the stretch is even.
        assert_eq!(widened((3840.0, 2160.0), (5160.0, 2160.0)), 5160.0);
        assert_eq!(widened((3840.0, 2160.0), (7680.0, 2160.0)), 7680.0);
        assert_eq!(widened((3840.0, 2160.0), (3440.0, 1440.0)), 5160.0);
        for viewport in [(5160.0, 2160.0), (7680.0, 2160.0), (5120.0, 2160.0)] {
            let w = widened((3840.0, 2160.0), viewport);
            assert!((viewport.0 / w - viewport.1 / 2160.0).abs() < 1e-6, "even stretch on {viewport:?}");
        }
        // 16:9: nothing changes; a narrower or empty viewport neither.
        assert_eq!(widened((3840.0, 2160.0), (3840.0, 2160.0)), 3840.0);
        assert_eq!(widened((3840.0, 2160.0), (2560.0, 1440.0)), 3840.0);
        assert_eq!(widened((3840.0, 2160.0), (1920.0, 1200.0)), 3840.0);
        assert_eq!(widened((3840.0, 2160.0), (5160.0, 0.0)), 3840.0);
        assert_eq!(widened((3840.0, 2160.0), (5160.0, f32::NAN)), 3840.0);
    }

    #[test]
    fn the_loading_art_code_clips_a_wide_no_border_movie_and_runs_the_entry() {
        let entry = BASE + VIEW_UPDATE;
        let code = view_code(PAGE, entry);
        assert_eq!(code.len(), view_code(PAGE + 0x80, entry).len());
        let all = decode(&code, PAGE);
        jumps_land_inside(&all);
        // The entry's own five instructions, then back after them.
        let n = all.len();
        assert_eq!(ops(&all[n - 6..n - 1]), ops(&decode(&VIEW_ENTRY, 0)));
        assert_eq!(all[n - 1].code(), Op::Jmp_rel32_64);
        assert_eq!(all[n - 1].near_branch_target(), (entry + VIEW_ENTRY.len()) as u64);
        // The pushes and pops pair up on every way through.
        let pushes = all.iter().filter(|i| i.code() == Op::Push_r64).count();
        let pops = all.iter().filter(|i| i.code() == Op::Pop_r64).count();
        assert_eq!((pushes, pops), (2 + 4, 2), "rax and rdx, then the entry's four");
        // The first three checks skip the pushes, the width check skips only the stores.
        let first_push = all.iter().position(|i| i.code() == Op::Push_r64).unwrap();
        let pop_rax = all.iter().rposition(|i| i.code() == Op::Pop_r64).unwrap();
        for check in all[..first_push].iter().filter(|i| i.is_jcc_short()) {
            assert_eq!(check.near_branch_target(), all[pop_rax + 1].ip());
        }
        let wide = all[first_push..].iter().find(|i| i.is_jcc_short()).unwrap();
        assert_eq!(wide.near_branch_target(), all[pop_rax].ip());
        assert_eq!(all[pop_rax].op0_register(), Register::RAX);
        // Stores: the scissor's four and the flag, on the movie.
        let stores: Vec<u64> = all
            .iter()
            .filter(|i| i.op_count() == 2 && i.op_kind(0) == iced_x86::OpKind::Memory && i.code() != Op::Cmp_rm32_imm8)
            .map(|i| {
                assert_eq!(i.memory_base(), Register::RCX);
                i.memory_displacement64()
            })
            .collect();
        assert_eq!(stores, [0xc0, 0xc4, 0xc8, 0xcc, 0xd0]);
    }

    /// The scissor the hook writes, worked out as its code does.
    fn clip(viewport: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
        let (left, top, width, height) = viewport;
        if height <= 0 || width <= 0 {
            return None;
        }
        let middle = (i64::from(height) * 16 / 9) as i32;
        (middle < width).then(|| (left + (width - middle) / 2, top, middle, height))
    }

    #[test]
    fn the_loading_art_is_its_16_9_middle_on_21_9_and_32_9_and_unclipped_on_16_9() {
        // The wide stages: the 3840x2160 middle.
        assert_eq!(clip((0, 0, 5160, 2160)), Some((660, 0, 3840, 2160)));
        assert_eq!(clip((0, 0, 7680, 2160)), Some((1920, 0, 3840, 2160)));
        assert_eq!(clip((0, 0, 5120, 2160)), Some((640, 0, 3840, 2160)));
        assert_eq!(clip((10, 20, 3440, 1440)), Some((10 + 440, 20, 2560, 1440)));
        // 16:9 and narrower: no clip.
        assert_eq!(clip((0, 0, 3840, 2160)), None);
        assert_eq!(clip((0, 0, 2560, 1440)), None);
        assert_eq!(clip((0, 0, 1920, 1200)), None);
        assert_eq!(clip((0, 0, 5160, 0)), None);
    }

    #[test]
    fn no_border_is_read_as_show_all_and_nothing_else_changes() {
        let site = BASE + SCALE_MODE_READ;
        let code = scale_mode_code(PAGE, site);
        let all = decode(&code, PAGE);
        jumps_land_inside(&all);
        assert_eq!(ops(&all), [Op::Mov_r32_rm32, Op::Cmp_rm32_imm8, Op::Jne_rel8_64, Op::Mov_r32_imm32, Op::Jmp_rel32_64]);
        assert_eq!(all[1].immediate32(), 3);
        assert_eq!(all[3].immediate32(), 1);
        assert_eq!(all[2].near_branch_target(), all[4].ip());
        assert_eq!(all[4].near_branch_target(), (site + 6) as u64);
    }
}
