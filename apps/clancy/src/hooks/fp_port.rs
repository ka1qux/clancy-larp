//! Native First-Person camera mode, driver head-bone vehicle attachment, and
//! pause-menu First-Person settings unlock (ported from ReVIctory 36463ab + 32ee289).

use std::ffi::c_char;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use clancy_loader::{DetourError, call_site, detour, patch, replace};

const ACTION_VIEW_CYCLE_NEXT: u32 = 0xbd4a_4d8d;
const ACTION_VIEW_CYCLE_ALT: u32 = 0xb363_75c2;

static LAST_TOGGLE_STATE: AtomicBool = AtomicBool::new(false);
static LAST_VIEW_MODE_MGR: AtomicUsize = AtomicUsize::new(0);
static FP_JUST_EXITED: AtomicBool = AtomicBool::new(false);
static FP_WAS_ACTIVE: AtomicBool = AtomicBool::new(false);
static FP_LAST_DIAG: AtomicU64 = AtomicU64::new(0);
static FP_LOGGED_MODES: AtomicU32 = AtomicU32::new(0);
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct HeadMeta([u8; 0xc0]);

const fn make_fallback_head_meta() -> HeadMeta {
    let mut buf = [0u8; 0xc0];
    let bone = 0x796eu32.to_le_bytes(); // RAGE SKEL_Head
    buf[0x20] = bone[0];
    buf[0x21] = bone[1];
    buf[0x22] = bone[2];
    buf[0x23] = bone[3];
    HeadMeta(buf)
}

static FALLBACK_HEAD_META: HeadMeta = make_fallback_head_meta();

/// Rust-owned copy of the `0xc0`-byte `camFirstPersonPositionBehaviorMetadata` POD struct
/// captured by value during a live `mode == 0` call. No raw pointer into game-allocated
/// behavior or metadata memory is retained across calls.
static CACHED_HEAD_META: std::sync::OnceLock<HeadMeta> = std::sync::OnceLock::new();

static ADDR_COND_ATTR_ID: AtomicUsize = AtomicUsize::new(0);
static ADDR_TEXT_LOOKUP_ORIG: AtomicUsize = AtomicUsize::new(0);
static ADDR_VIS_CHECK_ORIG: AtomicUsize = AtomicUsize::new(0);
static ADDR_HAS_INPUT_ACTION: AtomicUsize = AtomicUsize::new(0);
static ADDR_CYCLE_VIEW_MODE: AtomicUsize = AtomicUsize::new(0);
static ADDR_ENFORCE_FP: AtomicUsize = AtomicUsize::new(0);
static ADDR_SET_VIEW_MODE: AtomicUsize = AtomicUsize::new(0);
static ADDR_GAMEPLAY_DIRECTOR_PTR: AtomicUsize = AtomicUsize::new(0);
static ADDR_FOLLOW_VEHICLE_PTR: AtomicUsize = AtomicUsize::new(0);
static ADDR_FP_ATTACH_ORIG: AtomicUsize = AtomicUsize::new(0);
static ADDR_FP_HEAD_POS: AtomicUsize = AtomicUsize::new(0);
static ADDR_FP_PITCH_OFFSET: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct FakeTextEntryVtable {
    dtor: extern "system" fn(*const FakeTextEntry),
    get_text: extern "system" fn(*const FakeTextEntry, u8, *mut u8) -> u8,
    get_flag_10: extern "system" fn(*const FakeTextEntry) -> u8,
    get_flag_18: extern "system" fn(*const FakeTextEntry) -> u8,
    get_flag_20: extern "system" fn(*const FakeTextEntry) -> u8,
    get_flag_28: extern "system" fn(*const FakeTextEntry) -> u8,
}

#[repr(C)]
struct FakeTextEntry {
    vtable: &'static FakeTextEntryVtable,
    text: *const c_char,
}

// SAFETY: `FakeTextEntry` is immutable after construction and only points to
// `'static` NUL-terminated ASCII string literals and a `'static` vtable.
unsafe impl Sync for FakeTextEntry {}

extern "system" fn fake_dtor(_this: *const FakeTextEntry) {}

extern "system" fn fake_get_text(this: *const FakeTextEntry, _variant: u8, out_buf: *mut u8) -> u8 {
    if this.is_null() || out_buf.is_null() {
        return 0;
    }
    // SAFETY: Caller passes a 32-byte result buffer whose `const char*` text slot is at +0x18.
    unsafe {
        out_buf.add(0x18).cast::<*const c_char>().write((*this).text);
    }
    1
}

extern "system" fn fake_flag_zero(_this: *const FakeTextEntry) -> u8 {
    0
}

static FAKE_VTABLE: FakeTextEntryVtable = FakeTextEntryVtable {
    dtor: fake_dtor,
    get_text: fake_get_text,
    get_flag_10: fake_flag_zero,
    get_flag_18: fake_flag_zero,
    get_flag_20: fake_flag_zero,
    get_flag_28: fake_flag_zero,
};

struct TextItem {
    hash: u32,
    entry: FakeTextEntry,
}

const fn item(hash: u32, text: &'static [u8]) -> TextItem {
    assert!(!text.is_empty() && text[text.len() - 1] == 0, "text must be NUL-terminated");
    TextItem {
        hash,
        entry: FakeTextEntry { vtable: &FAKE_VTABLE, text: text.as_ptr().cast() },
    }
}

/// English fallback text table for the unlocked native First-Person settings,
/// sorted strictly ascending by `hash` for binary search.
static TEXT_TABLE: &[TextItem] = &[
    item(0x01f0_6877, b"First Person Vehicle Field of View\0"),
    item(0x1551_c556, b"Enables first-person camera movement during combat rolls.\0"),
    item(0x1968_611c, b"First Person Control Scheme\0"),
    item(0x207c_42a3, b"Automatically levels the first-person camera while moving.\0"),
    item(0x33b7_0478, b"Enables head bobbing motion while moving in first person.\0"),
    item(0x3f5a_ef60, b"First Person Head Bobbing\0"),
    item(0x4228_4d54, b"Keeps the camera in first person while ragdolling.\0"),
    item(0x4823_f6ea, b"Adjusts the on-foot field of view in first person.\0"),
    item(0x56b9_4203, b"First Person Auto-Center Delay\0"),
    item(0x7913_3599, b"First Person Ragdoll\0"),
    item(0x7cc2_c84b, b"Controls first-person camera behavior while swimming underwater.\0"),
    item(0x9a2d_44bb, b"First Person Auto-Level Camera\0"),
    item(0xa0c6_63f9, b"Adjusts the aiming response curve for camera input.\0"),
    item(0xc01f_7b03, b"Adjusts the vehicle field of view in first person.\0"),
    item(0xc7a6_d2dd, b"First Person Combat Roll\0"),
    item(0xd95a_c7f9, b"First Person On-Foot Field of View\0"),
    item(0xe017_741f, b"Switches to third-person view while taking cover in first person.\0"),
    item(0xe2fa_d124, b"Adjusts how quickly the first-person camera auto-centers.\0"),
    item(0xefd8_009a, b"First Person Third-Person Cover\0"),
];

unsafe extern "system" fn text_lookup_hook(this: *const u8, hash: u32, a3: usize, a4: usize) -> *const u8 {
    let orig_addr = ADDR_TEXT_LOOKUP_ORIG.load(Ordering::Acquire);
    if orig_addr != 0 {
        type OrigFn = unsafe extern "system" fn(*const u8, u32, usize, usize) -> *const u8;
        // SAFETY: `orig_addr` points to the displaced prologue + jump back of `FUN_1437580d0`.
        let res = unsafe {
            let orig: OrigFn = std::mem::transmute(orig_addr);
            orig(this, hash, a3, a4)
        };
        if !res.is_null() {
            return res;
        }
    }
    match TEXT_TABLE.binary_search_by_key(&hash, |e| e.hash) {
        Ok(idx) => std::ptr::addr_of!(TEXT_TABLE[idx].entry).cast::<u8>(),
        Err(_) => std::ptr::null(),
    }
}

unsafe extern "system" fn vis_check_hook(widget: *mut u8) -> u8 {
    if !widget.is_null() {
        // SAFETY: `widget` is a valid settings widget passed to `FUN_1423a36d0`.
        unsafe {
            let par_member = widget.add(0x40).cast::<*const u8>().read();
            let attr_list: *const *const usize = if !par_member.is_null() {
                let member_data = par_member.add(8).cast::<*const u8>().read();
                if !member_data.is_null() {
                    member_data.cast::<*const *const usize>().read()
                } else {
                    std::ptr::null()
                }
            } else {
                let alt = widget.add(0x48).cast::<*const u8>().read();
                if !alt.is_null() {
                    alt.add(0x10).cast::<*const *const usize>().read()
                } else {
                    std::ptr::null()
                }
            };

            let cond_id_ptr = ADDR_COND_ATTR_ID.load(Ordering::Acquire) as *const u32;
            if !attr_list.is_null() && !cond_id_ptr.is_null() {
                let vtable = *attr_list;
                if !vtable.is_null() {
                    let get_attr_addr = *vtable.add(1);
                    if get_attr_addr != 0 {
                        type GetAttr = unsafe extern "system" fn(*const *const usize, u32) -> *const [u8; 4];
                        let get_attr: GetAttr = std::mem::transmute(get_attr_addr);
                        let cond_ptr = get_attr(attr_list, *cond_id_ptr);
                        if !cond_ptr.is_null() {
                            let [en_cond, _en_exp, vis_cond, vis_exp] = *cond_ptr;
                            // Unlock console-hidden First-Person settings (`vis_cond == 29`).
                            if en_cond == 0 && vis_exp == 1 && vis_cond == 29 {
                                widget.add(0x38).write(0);
                                return 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let orig_addr = ADDR_VIS_CHECK_ORIG.load(Ordering::Acquire);
    if orig_addr != 0 {
        type OrigFn = unsafe extern "system" fn(*mut u8) -> u8;
        // SAFETY: `orig_addr` points to the displaced prologue + jump back of `FUN_1423a36d0`.
        unsafe {
            let orig: OrigFn = std::mem::transmute(orig_addr);
            orig(widget)
        }
    } else {
        1
    }
}

unsafe extern "system" fn fp_toggle_input_check(count: u32, arr: *const *const u8, action_hash: u32) -> u8 {
    type HasInputAction = unsafe extern "system" fn(u32, *const *const u8, u32) -> u8;
    let has_action_addr = ADDR_HAS_INPUT_ACTION.load(Ordering::Acquire);
    if has_action_addr == 0 || !clancy_hle::firstperson::on() {
        return 0;
    }
    // SAFETY: `has_action_addr` is `FUN_14014c9a0` and `(count, arr)` come from `FUN_1442240e0`.
    unsafe {
        let has_action: HasInputAction = std::mem::transmute(has_action_addr);
        if has_action(count, arr, action_hash) != 0 {
            return 1;
        }
        let mgr = LAST_VIEW_MODE_MGR.load(Ordering::Acquire) as *const u8;
        if !mgr.is_null()
            && mgr.add(0x98).cast::<i32>().read() == 2
            && (has_action(count, arr, ACTION_VIEW_CYCLE_NEXT) != 0
                || has_action(count, arr, ACTION_VIEW_CYCLE_ALT) != 0)
        {
            FP_JUST_EXITED.store(true, Ordering::Release);
            return 1;
        }
    }
    0
}

unsafe extern "system" fn fp_cycle_view_mode(mgr: *mut u8) {
    type CycleFn = unsafe extern "system" fn(*mut u8);
    type SetModeFn = unsafe extern "system" fn(*mut u8, i32);
    if mgr.is_null() {
        return;
    }
    let cycle_addr = ADDR_CYCLE_VIEW_MODE.load(Ordering::Acquire);
    let set_mode_addr = ADDR_SET_VIEW_MODE.load(Ordering::Acquire);
    if cycle_addr == 0 {
        return;
    }
    // SAFETY: `mgr` is the live `camViewModeManager` singleton.
    unsafe {
        if FP_JUST_EXITED.swap(false, Ordering::AcqRel) {
            mgr.add(0xac).cast::<i32>().write(0);
            mgr.add(0xd9).write(0);
            return;
        }
        let prev_ac = mgr.add(0xac).cast::<i32>().read();
        let prev_d9 = mgr.add(0xd9).read();
        let cycle: CycleFn = std::mem::transmute(cycle_addr);
        cycle(mgr);

        if clancy_hle::firstperson::on() && set_mode_addr != 0 {
            let new_ac = mgr.add(0xac).cast::<i32>().read();
            let new_d9 = mgr.add(0xd9).read();
            if prev_ac < 2 && (new_ac != prev_ac + 1 || new_d9 != 0) {
                mgr.add(0xac).cast::<i32>().write((prev_ac + 1).max(0));
                mgr.add(0xd9).write(0);
                return;
            }
            let enter_fp = prev_ac >= 2 && (new_d9 != 0 || prev_d9 != 0 || new_ac <= prev_ac);
            if enter_fp {
                let d3 = mgr.add(0xd3).read();
                let de = mgr.add(0xde).read();
                let d6 = mgr.add(0xd6).read();
                let a8 = mgr.add(0xa8).cast::<i32>().read();
                if d3 == 0 && de == 0 && !(d6 == 1 && a8 == 0) {
                    let set_mode: SetModeFn = std::mem::transmute(set_mode_addr);
                    set_mode(mgr, 2);
                    mgr.add(0xac).cast::<i32>().write(0);
                    mgr.add(0xd9).write(0);
                }
            }
        }
    }
}

unsafe extern "system" fn fp_enforce_restrictions(mgr: *mut u8) {
    type EnforceFn = unsafe extern "system" fn(*mut u8);
    type SetModeFn = unsafe extern "system" fn(*mut u8, i32);
    if mgr.is_null() {
        return;
    }
    LAST_VIEW_MODE_MGR.store(mgr as usize, Ordering::Release);
    FP_JUST_EXITED.store(false, Ordering::Release);

    let enforce_addr = ADDR_ENFORCE_FP.load(Ordering::Acquire);
    let set_mode_addr = ADDR_SET_VIEW_MODE.load(Ordering::Acquire);
    if enforce_addr == 0 {
        return;
    }

    let enabled = clancy_hle::firstperson::on();
    if LAST_TOGGLE_STATE.swap(enabled, Ordering::AcqRel) != enabled && set_mode_addr != 0 {
        // SAFETY: `mgr` is the live `camViewModeManager` singleton on the game thread.
        unsafe {
            let set_mode: SetModeFn = std::mem::transmute(set_mode_addr);
            if enabled {
                set_mode(mgr, 2);
                mgr.add(0xac).cast::<i32>().write(0);
                mgr.add(0xd9).write(0);
            } else {
                set_mode(mgr, 0);
                mgr.add(0xd8).write(1);
            }
        }
    }

    // SAFETY: `mgr` is the live `camViewModeManager` (`0x2b95ea5e`).
    unsafe {
        let enforce: EnforceFn = std::mem::transmute(enforce_addr);
        if !enabled {
            if mgr.add(0x98).cast::<i32>().read() == 2 && set_mode_addr != 0 {
                let set_mode: SetModeFn = std::mem::transmute(set_mode_addr);
                set_mode(mgr, 0);
                mgr.add(0xd8).write(1);
            }
            enforce(mgr);
        } else {
            let meta_expr = mgr.add(0x30).cast::<usize>().read();
            let meta_val_ptr = mgr.add(0x38).cast::<*const u8>().read();
            let meta_disable = if meta_expr != 0 && !meta_val_ptr.is_null() { *meta_val_ptr } else { 0 };
            let d3 = mgr.add(0xd3).read();
            let de = mgr.add(0xde).read();
            let d6 = mgr.add(0xd6).read();
            let a8 = mgr.add(0xa8).cast::<i32>().read();

            mgr.add(0x30).cast::<usize>().write(0);
            enforce(mgr);
            mgr.add(0x30).cast::<usize>().write(meta_expr);

            let now_fp = mgr.add(0x98).cast::<i32>().read() == 2;
            if now_fp {
                if mgr.add(0xd9).read() != 0 {
                    mgr.add(0xd9).write(0);
                }
                if mgr.add(0xac).cast::<i32>().read() > 2 {
                    mgr.add(0xac).cast::<i32>().write(0);
                }
            }

            let was_fp = FP_WAS_ACTIVE.swap(now_fp, Ordering::AcqRel);
            if now_fp || was_fp {
                let in_veh = {
                    let p = ADDR_FOLLOW_VEHICLE_PTR.load(Ordering::Acquire) as *const usize;
                    !p.is_null() && p.read() != 0
                };
                let (cam_dir_bec, cam_hash) = {
                    let p = ADDR_GAMEPLAY_DIRECTOR_PTR.load(Ordering::Acquire) as *const *const u8;
                    let dir = if !p.is_null() { p.read() } else { std::ptr::null() };
                    if dir.is_null() {
                        (0u8, 0u32)
                    } else {
                        let bec = dir.add(0xbec).read();
                        let cam = dir.add(0x910).cast::<*const u8>().read();
                        let hash = if !cam.is_null() {
                            let meta = cam.add(0x10).cast::<*const u8>().read();
                            if !meta.is_null() { meta.add(8).cast::<u32>().read() } else { 0 }
                        } else {
                            0
                        };
                        (bec, hash)
                    }
                };
                let diag_key = (u64::from(now_fp) << 40)
                    | (u64::from(in_veh) << 39)
                    | (u64::from(cam_dir_bec) << 32)
                    | u64::from(cam_hash);
                let prev_diag = FP_LAST_DIAG.swap(diag_key, Ordering::AcqRel);
                if now_fp != was_fp || diag_key != prev_diag {
                    let ac = mgr.add(0xac).cast::<i32>().read();
                    let d9 = mgr.add(0xd9).read();
                    tracing::debug!(
                        active = now_fp,
                        in_veh,
                        cam_dir_bec,
                        cam_hash = format_args!("0x{cam_hash:08x}"),
                        ac,
                        d9,
                        meta_disable,
                        d3,
                        de,
                        d6,
                        a8,
                        "first_person: view mode state changed"
                    );
                }
            }
            return;
        }

        let now_fp = mgr.add(0x98).cast::<i32>().read() == 2;
        FP_WAS_ACTIVE.store(now_fp, Ordering::Release);
        FP_LAST_DIAG.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn fp_is_hood_cam(mgr: *const u8) -> u8 {
    if mgr.is_null() {
        return 0;
    }
    // SAFETY: offsets match `FUN_14510c6b0` in `game_scarlett_master.exe` 1.0.2.1.
    unsafe {
        if clancy_hle::firstperson::on() && mgr.add(0x98).cast::<i32>().read() == 2 {
            return 0;
        }
        if mgr.add(0xdc).read() == 1 {
            return mgr.add(0xdb).read();
        }
        if mgr.add(0xe7).read() != 0 {
            return 0;
        }
        if mgr.add(0xe6).read() != 0 {
            return 1;
        }
        mgr.add(0xd9).read()
    }
}

unsafe extern "system" fn fp_veh_attach_pos(
    behavior: *mut u8,
    out_pos: *mut [f32; 4],
    ped: *const u8,
    veh: *const u8,
    offset: *mut [f32; 4],
) {
    type AttachOrigFn = unsafe extern "system" fn(*mut u8, *mut [f32; 4], *const u8, *const u8, *mut [f32; 4]);
    type HeadPosFn = unsafe extern "system" fn(*mut u8, *mut [f32; 4], *const u8, *const u8, *mut [f32; 4]);
    type PitchCurveFn = unsafe extern "system" fn(*mut u8, *mut [f32; 4]);

    let (meta, mode) = if !behavior.is_null() {
        // SAFETY: `*(behavior + 0x48)` points to `0x44c410da` metadata with attach-mode enum at `+0x1c`.
        unsafe {
            let meta = behavior.add(0x48).cast::<*const u8>().read();
            let mode = if !meta.is_null() { meta.add(0x1c).cast::<u32>().read() } else { u32::MAX };
            (meta, mode)
        }
    } else {
        (std::ptr::null(), u32::MAX)
    };

    if mode == 0 && !meta.is_null() {
        // SAFETY: `meta` is read from the live `behavior` for this call only and copied by value.
        unsafe { cache_head_meta_from_live_call(meta) };
    }

    let redirect_veh_to_head = should_redirect_veh_to_head(
        mode,
        clancy_hle::firstperson::on(),
        !out_pos.is_null(),
        !offset.is_null(),
        !ped.is_null(),
        !veh.is_null(),
        ped != veh,
    );

    if redirect_veh_to_head {
        let head_fn_addr = ADDR_FP_HEAD_POS.load(Ordering::Acquire);
        let pitch_fn_addr = ADDR_FP_PITCH_OFFSET.load(Ordering::Acquire);
        if head_fn_addr != 0 && pitch_fn_addr != 0 {
            let (head_meta, used_cached_meta) = active_head_meta();
            let head_meta_ptr = std::ptr::addr_of!(*head_meta).cast::<u8>();
            let mut fake_beh = [0usize; 12];
            fake_beh[0x48 / std::mem::size_of::<usize>()] = head_meta_ptr as usize;
            let mut head_pos = [0.0f32; 4];
            let mut head_off = [0.0f32; 4];
            // SAFETY: `head_fn` (`FUN_14427e850`) transforms the driver's head bone into `veh`-local space,
            // reading only from `'static` Rust-owned `head_meta`.
            unsafe {
                let head_fn: HeadPosFn = std::mem::transmute(head_fn_addr);
                head_fn(fake_beh.as_mut_ptr().cast(), &mut head_pos, ped, veh, &mut head_off);
            }
            let valid = head_pos[0].is_finite()
                && head_pos[1].is_finite()
                && head_pos[2].is_finite()
                && (head_pos[0] != 0.0 || head_pos[1] != 0.0 || head_pos[2] != 0.0);
            if valid {
                // SAFETY: `out_pos` and `offset` were verified non-null by `should_redirect_veh_to_head`;
                // `head_meta_ptr` points to `'static` Rust-owned `HeadMeta`.
                unsafe {
                    let head_meta_off = head_meta_ptr.add(0x40).cast::<[f32; 4]>().read();
                    out_pos.write(head_pos);
                    offset.write(head_meta_off);
                    let pitch_fn: PitchCurveFn = std::mem::transmute(pitch_fn_addr);
                    pitch_fn(behavior, offset);

                    let bit = 1u32 << mode;
                    if (FP_LOGGED_MODES.fetch_or(bit, Ordering::AcqRel) & bit) == 0 {
                        let head_bone = head_meta_ptr.add(0x20).cast::<u32>().read();
                        tracing::info!(
                            mode,
                            used_cached_meta,
                            head_bone = format_args!("0x{head_bone:08x}"),
                            head_pos = ?head_pos,
                            "first_person: redirected vehicle attach to driver head bone"
                        );
                    }
                }
                return;
            }
        }
    }

    let orig_addr = ADDR_FP_ATTACH_ORIG.load(Ordering::Acquire);
    if orig_addr != 0 {
        // SAFETY: `orig_addr` is the original trampoline of `FUN_14427e590`.
        unsafe {
            let orig: AttachOrigFn = std::mem::transmute(orig_addr);
            orig(behavior, out_pos, ped, veh, offset);
        }
    }
}

struct AppliedPatch {
    target: usize,
    patched: Vec<u8>,
    original: Vec<u8>,
}

fn reset_runtime_state() {
    ADDR_COND_ATTR_ID.store(0, Ordering::Release);
    ADDR_TEXT_LOOKUP_ORIG.store(0, Ordering::Release);
    ADDR_VIS_CHECK_ORIG.store(0, Ordering::Release);
    ADDR_HAS_INPUT_ACTION.store(0, Ordering::Release);
    ADDR_CYCLE_VIEW_MODE.store(0, Ordering::Release);
    ADDR_ENFORCE_FP.store(0, Ordering::Release);
    ADDR_SET_VIEW_MODE.store(0, Ordering::Release);
    ADDR_GAMEPLAY_DIRECTOR_PTR.store(0, Ordering::Release);
    ADDR_FOLLOW_VEHICLE_PTR.store(0, Ordering::Release);
    ADDR_FP_ATTACH_ORIG.store(0, Ordering::Release);
    ADDR_FP_HEAD_POS.store(0, Ordering::Release);
    ADDR_FP_PITCH_OFFSET.store(0, Ordering::Release);

    LAST_TOGGLE_STATE.store(false, Ordering::Release);
    LAST_VIEW_MODE_MGR.store(0, Ordering::Release);
    FP_JUST_EXITED.store(false, Ordering::Release);
    FP_WAS_ACTIVE.store(false, Ordering::Release);
    FP_LAST_DIAG.store(0, Ordering::Release);
    FP_LOGGED_MODES.store(0, Ordering::Release);
}

fn publish_addrs(fp: &clancy_game::hooks::FirstPerson, base: usize) {
    ADDR_COND_ATTR_ID.store(base + fp.cond_attr_id_at, Ordering::Release);
    ADDR_HAS_INPUT_ACTION.store(base + fp.has_input_action, Ordering::Release);
    ADDR_CYCLE_VIEW_MODE.store(base + fp.cycle_view_mode, Ordering::Release);
    ADDR_ENFORCE_FP.store(base + fp.enforce_restrictions, Ordering::Release);
    ADDR_SET_VIEW_MODE.store(base + fp.set_view_mode, Ordering::Release);
    ADDR_GAMEPLAY_DIRECTOR_PTR.store(base + fp.gameplay_director_ptr_at, Ordering::Release);
    ADDR_FOLLOW_VEHICLE_PTR.store(base + fp.follow_vehicle_ptr_at, Ordering::Release);
    ADDR_FP_HEAD_POS.store(base + fp.head_pos, Ordering::Release);
    ADDR_FP_PITCH_OFFSET.store(base + fp.pitch_offset, Ordering::Release);

    LAST_TOGGLE_STATE.store(clancy_hle::firstperson::on(), Ordering::Release);
    LAST_VIEW_MODE_MGR.store(0, Ordering::Release);
    FP_JUST_EXITED.store(false, Ordering::Release);
    FP_WAS_ACTIVE.store(false, Ordering::Release);
    FP_LAST_DIAG.store(0, Ordering::Release);
    FP_LOGGED_MODES.store(0, Ordering::Release);
}

/// # Safety
/// `target` must be mapped and readable for `expected.len()` bytes.
unsafe fn verify_target_bytes(target: usize, expected: &[u8], rip_relative: &[usize]) -> Result<(), DetourError> {
    let len = expected.len();
    if !(5..=19).contains(&len) {
        return Err(DetourError::Length(len));
    }
    if let Some(&at) = rip_relative.iter().find(|&&at| at + 4 > len) {
        return Err(DetourError::Displacement(at));
    }
    // SAFETY: Caller guarantees `target` is mapped for `len` bytes.
    if unsafe { std::slice::from_raw_parts(target as *const u8, len) } != expected {
        return Err(DetourError::OtherCode(target));
    }
    Ok(())
}

/// # Safety
/// Every target described by `fp` relative to `base` must point to mapped title code
/// while no title thread is executing it.
unsafe fn install_with(fp: &clancy_game::hooks::FirstPerson, base: usize) -> Result<(), DetourError> {
    if fp.input_call.bytes[0] != 0xE8 {
        return Err(DetourError::OtherCode(base + fp.input_call.rva));
    }
    if fp.cycle_call.bytes[0] != 0xE8 {
        return Err(DetourError::OtherCode(base + fp.cycle_call.rva));
    }
    if fp.enforce_call.bytes[0] != 0xE8 {
        return Err(DetourError::OtherCode(base + fp.enforce_call.rva));
    }

    // Pre-flight check all 7 target byte signatures before mutating any code or globals.
    // SAFETY: Caller guarantees all hook targets are mapped.
    unsafe {
        verify_target_bytes(base + fp.text_lookup.rva, fp.text_lookup.entry, fp.text_lookup.rip_relative)?;
        verify_target_bytes(base + fp.vis_check.rva, fp.vis_check.entry, fp.vis_check.rip_relative)?;
        verify_target_bytes(base + fp.input_call.rva, &fp.input_call.bytes, &[])?;
        verify_target_bytes(base + fp.cycle_call.rva, &fp.cycle_call.bytes, &[])?;
        verify_target_bytes(base + fp.enforce_call.rva, &fp.enforce_call.bytes, &[])?;
        verify_target_bytes(base + fp.is_hood_cam.rva, fp.is_hood_cam.entry, fp.is_hood_cam.rip_relative)?;
        verify_target_bytes(base + fp.attach_pos.rva, fp.attach_pos.entry, fp.attach_pos.rip_relative)?;
    }

    let mut applied: Vec<AppliedPatch> = Vec::with_capacity(7);
    let record_step = |applied: &mut Vec<AppliedPatch>,
                       target: usize,
                       orig_bytes: &[u8],
                       step: Result<(), DetourError>|
     -> Result<(), DetourError> {
        step?;
        // SAFETY: `step` just wrote `orig_bytes.len()` bytes at `target`.
        let patched = unsafe { std::slice::from_raw_parts(target as *const u8, orig_bytes.len()).to_vec() };
        applied.push(AppliedPatch { target, patched, original: orig_bytes.to_vec() });
        Ok(())
    };

    // SAFETY: Targets were verified above and no title code is executing.
    let result = unsafe {
        let t_text = base + fp.text_lookup.rva;
        record_step(
            &mut applied,
            t_text,
            fp.text_lookup.entry,
            detour(
                t_text,
                fp.text_lookup.entry,
                fp.text_lookup.rip_relative,
                text_lookup_hook as *const () as usize,
                &ADDR_TEXT_LOOKUP_ORIG,
            ),
        )
        .and_then(|()| {
            let t_vis = base + fp.vis_check.rva;
            record_step(
                &mut applied,
                t_vis,
                fp.vis_check.entry,
                detour(
                    t_vis,
                    fp.vis_check.entry,
                    fp.vis_check.rip_relative,
                    vis_check_hook as *const () as usize,
                    &ADDR_VIS_CHECK_ORIG,
                ),
            )
        })
        .and_then(|()| {
            let t_in = base + fp.input_call.rva;
            record_step(
                &mut applied,
                t_in,
                &fp.input_call.bytes,
                call_site(t_in, &fp.input_call.bytes, fp_toggle_input_check as *const () as usize),
            )
        })
        .and_then(|()| {
            let t_cyc = base + fp.cycle_call.rva;
            record_step(
                &mut applied,
                t_cyc,
                &fp.cycle_call.bytes,
                call_site(t_cyc, &fp.cycle_call.bytes, fp_cycle_view_mode as *const () as usize),
            )
        })
        .and_then(|()| {
            let t_enf = base + fp.enforce_call.rva;
            record_step(
                &mut applied,
                t_enf,
                &fp.enforce_call.bytes,
                call_site(t_enf, &fp.enforce_call.bytes, fp_enforce_restrictions as *const () as usize),
            )
        })
        .and_then(|()| {
            let t_hood = base + fp.is_hood_cam.rva;
            record_step(
                &mut applied,
                t_hood,
                fp.is_hood_cam.entry,
                replace(t_hood, fp.is_hood_cam.entry, fp_is_hood_cam as *const () as usize),
            )
        })
        .and_then(|()| {
            let t_att = base + fp.attach_pos.rva;
            record_step(
                &mut applied,
                t_att,
                fp.attach_pos.entry,
                detour(
                    t_att,
                    fp.attach_pos.entry,
                    fp.attach_pos.rip_relative,
                    fp_veh_attach_pos as *const () as usize,
                    &ADDR_FP_ATTACH_ORIG,
                ),
            )
        })
    };

    match result {
        Ok(()) => {
            publish_addrs(fp, base);
            Ok(())
        }
        Err(err) => {
            for entry in applied.iter().rev() {
                // SAFETY: Reverts our just-written patch back to its exact original bytes.
                if let Err(rb_err) = unsafe { patch(entry.target, &entry.patched, &entry.original) } {
                    tracing::error!(
                        target = format_args!("{:#x}", entry.target),
                        error = %rb_err,
                        "hook: failed to roll back partial first-person patch"
                    );
                }
            }
            reset_runtime_state();
            Err(err)
        }
    }
}

pub fn install(blake3_hex: &str, base: usize) {
    let Some(fp) = clancy_game::hooks::hooks(blake3_hex).and_then(|h| h.first_person.as_ref()) else {
        tracing::warn!("hook: none for this build (first-person): the first-person option does nothing");
        return;
    };

    // SAFETY: The table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet; `install_with` validates all sites and rolls back on any error.
    match unsafe { install_with(fp, base) } {
        Ok(()) => tracing::debug!(
            "hook: native first-person view cycle, driver head-bone vehicle camera, and camera menu settings active"
        ),
        Err(e) => tracing::warn!(
            "hook: native first-person hooks not placed: {e}; the first-person option does nothing"
        ),
    }
}
fn should_redirect_veh_to_head(
    mode: u32,
    fp_on: bool,
    out_pos_valid: bool,
    offset_valid: bool,
    ped_valid: bool,
    veh_valid: bool,
    distinct_entities: bool,
) -> bool {
    matches!(mode, 1..=3)
        && fp_on
        && out_pos_valid
        && offset_valid
        && ped_valid
        && veh_valid
        && distinct_entities
}

/// Copies the `0xc0`-byte metadata struct by value during a live `mode == 0` call so no raw
/// pointer into title-owned memory is retained after the call returns.
///
/// # Safety
/// `meta` must be valid for reads of `size_of::<HeadMeta>()` (`0xc0`) bytes for the duration
/// of the current call.
unsafe fn cache_head_meta_from_live_call(meta: *const u8) {
    if meta.is_null() {
        return;
    }
    // SAFETY: Caller guarantees `meta` points to a live `0xc0`-byte metadata block for this call.
    let bone_tag = unsafe { meta.add(0x20).cast::<u32>().read_unaligned() };
    if bone_tag != 0 {
        let _ = CACHED_HEAD_META.get_or_init(|| {
            // SAFETY: Copies the POD metadata bytes by value before the live call unwinds.
            unsafe { meta.cast::<HeadMeta>().read_unaligned() }
        });
    }
}

fn active_head_meta() -> (&'static HeadMeta, bool) {
    match CACHED_HEAD_META.get() {
        Some(cached) => (cached, true),
        None => (&FALLBACK_HEAD_META, false),
    }
}

#[cfg(test)]
mod veh_attach_tests {
    use super::{active_head_meta, cache_head_meta_from_live_call, should_redirect_veh_to_head};

    #[test]
    fn falls_back_to_original_attach_when_offset_is_null() {
        assert!(!should_redirect_veh_to_head(1, true, true, false, true, true, true));
        assert!(!should_redirect_veh_to_head(2, true, false, true, true, true, true));
        assert!(should_redirect_veh_to_head(1, true, true, true, true, true, true));
    }

    #[test]
    fn survives_repeated_behavior_create_destroy_reattach_cycles() {
        let expected_bone: u32 = 0x796e;
        let expected_offset: [f32; 4] = [0.02, 0.14, 0.67, 0.0];

        // Cycle 1: allocate temporary heap behavior + metadata, capture by value, then destroy both.
        {
            let mut live_meta = Box::new([0u8; 0xc0]);
            live_meta[0x20..0x24].copy_from_slice(&expected_bone.to_le_bytes());
            for (idx, val) in expected_offset.iter().enumerate() {
                let start = 0x40 + idx * 4;
                live_meta[start..start + 4].copy_from_slice(&val.to_le_bytes());
            }
            let mut live_behavior = vec![0usize; 12];
            live_behavior[0x48 / std::mem::size_of::<usize>()] = live_meta.as_ptr() as usize;

            // SAFETY: `live_meta` is valid for `0xc0` bytes during this call.
            unsafe { cache_head_meta_from_live_call(live_meta.as_ptr()) };
            drop(live_behavior);
            drop(live_meta);
        }

        // Cycles 2..=5: destroy and recreate transient behaviors, then reattach using `'static` copy.
        for _ in 0..4 {
            let transient_meta = Box::new([0xFFu8; 0xc0]);
            let (resolved, used_cached) = active_head_meta();
            assert!(used_cached);
            let ptr = std::ptr::addr_of!(*resolved).cast::<u8>();
            // SAFETY: `resolved` is `'static` Rust-owned `HeadMeta`.
            unsafe {
                let bone = ptr.add(0x20).cast::<u32>().read();
                let off = ptr.add(0x40).cast::<[f32; 4]>().read();
                assert_eq!(bone, expected_bone);
                assert_eq!(off, expected_offset);
            }
            drop(transient_meta);
        }
    }
}

#[cfg(all(test, windows))]
mod install_tests {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    use clancy_game::hooks::{FirstPerson, FirstPersonCall, Function};
    use clancy_loader::DetourError;

    use super::{
        ADDR_COND_ATTR_ID, ADDR_CYCLE_VIEW_MODE, ADDR_ENFORCE_FP, ADDR_FOLLOW_VEHICLE_PTR, ADDR_FP_ATTACH_ORIG,
        ADDR_FP_HEAD_POS, ADDR_FP_PITCH_OFFSET, ADDR_GAMEPLAY_DIRECTOR_PTR, ADDR_HAS_INPUT_ACTION,
        ADDR_SET_VIEW_MODE, ADDR_TEXT_LOOKUP_ORIG, ADDR_VIS_CHECK_ORIG, install_with, reset_runtime_state,
    };

    const PAGE_SIZE: usize = 0x1000;
    const ALLOC_GRANULARITY: usize = 0x10000;
    const INVALID_HANDLE_VALUE: isize = -1;
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_EXECUTE_READ: u32 = 0x20;
    const FILE_MAP_WRITE: u32 = 0x0002;
    const FILE_MAP_READ: u32 = 0x0004;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(addr: *mut c_void, size: usize, alloc_type: u32, protect: u32) -> *mut c_void;
        fn VirtualProtect(addr: *mut c_void, size: usize, new_protect: u32, old_protect: *mut u32) -> i32;
        fn VirtualFree(addr: *mut c_void, size: usize, free_type: u32) -> i32;
        fn CreateFileMappingW(
            file: isize,
            attrs: *const c_void,
            protect: u32,
            max_size_high: u32,
            max_size_low: u32,
            name: *const u16,
        ) -> isize;
        fn MapViewOfFile(
            mapping: isize,
            desired_access: u32,
            offset_high: u32,
            offset_low: u32,
            num_bytes: usize,
        ) -> *mut c_void;
        fn UnmapViewOfFile(base_addr: *const c_void) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    fn assert_all_addrs_zero() {
        assert_eq!(ADDR_COND_ATTR_ID.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_TEXT_LOOKUP_ORIG.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_VIS_CHECK_ORIG.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_HAS_INPUT_ACTION.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_CYCLE_VIEW_MODE.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_ENFORCE_FP.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_SET_VIEW_MODE.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_GAMEPLAY_DIRECTOR_PTR.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_FOLLOW_VEHICLE_PTR.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_FP_ATTACH_ORIG.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_FP_HEAD_POS.load(Ordering::Acquire), 0);
        assert_eq!(ADDR_FP_PITCH_OFFSET.load(Ordering::Acquire), 0);
    }

    #[test]
    fn install_rolls_back_earlier_patches_and_clears_addrs_on_late_failure() {
        const TEXT_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
        const VIS_ENTRY: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28];
        const INPUT_BYTES: [u8; 5] = [0xE8, 0x10, 0x00, 0x00, 0x00];
        const CYCLE_BYTES: [u8; 5] = [0xE8, 0x20, 0x00, 0x00, 0x00];
        const ENFORCE_BYTES: [u8; 5] = [0xE8, 0x30, 0x00, 0x00, 0x00];
        const HOOD_ENTRY: &[u8] = &[0x80, 0xB9, 0xDC, 0x00, 0x00, 0x00, 0x01];
        const ATTACH_ENTRY: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0xC5, 0xF8, 0x57, 0xC0];

        // SAFETY: Maps a read-only section view for hook 7 (`attach_pos`) so `VirtualProtect`
        // fails deterministically after hooks 1..=6 succeed on an RX page below it.
        unsafe {
            reset_runtime_state();

            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                PAGE_SIZE as u32,
                std::ptr::null(),
            );
            assert_ne!(mapping, 0);

            let rw = MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, PAGE_SIZE);
            assert!(!rw.is_null());
            std::ptr::copy_nonoverlapping(ATTACH_ENTRY.as_ptr(), rw.cast::<u8>(), ATTACH_ENTRY.len());
            assert_ne!(UnmapViewOfFile(rw), 0);

            let ro = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, PAGE_SIZE);
            assert!(!ro.is_null());
            let ro_addr = ro as usize;

            // Allocate the RX page for hooks 1..=6 at a lower virtual address so `ro_addr - base`
            // is a valid positive RVA without wrapping.
            let mut region = std::ptr::null_mut();
            let mut candidate = (ro_addr & !(ALLOC_GRANULARITY - 1)).saturating_sub(ALLOC_GRANULARITY);
            while candidate >= ALLOC_GRANULARITY {
                let ptr = VirtualAlloc(
                    candidate as *mut c_void,
                    PAGE_SIZE,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                );
                if !ptr.is_null() {
                    region = ptr;
                    break;
                }
                candidate = candidate.saturating_sub(ALLOC_GRANULARITY);
            }
            assert!(!region.is_null());
            let base = region as usize;
            assert!(ro_addr > base);

            let rva_text = 0x000usize;
            let rva_vis = 0x040usize;
            let rva_input = 0x080usize;
            let rva_cycle = 0x0C0usize;
            let rva_enforce = 0x100usize;
            let rva_hood = 0x140usize;
            let rva_attach = ro_addr - base;

            std::ptr::copy_nonoverlapping(TEXT_ENTRY.as_ptr(), (base + rva_text) as *mut u8, TEXT_ENTRY.len());
            std::ptr::copy_nonoverlapping(VIS_ENTRY.as_ptr(), (base + rva_vis) as *mut u8, VIS_ENTRY.len());
            std::ptr::copy_nonoverlapping(INPUT_BYTES.as_ptr(), (base + rva_input) as *mut u8, INPUT_BYTES.len());
            std::ptr::copy_nonoverlapping(CYCLE_BYTES.as_ptr(), (base + rva_cycle) as *mut u8, CYCLE_BYTES.len());
            std::ptr::copy_nonoverlapping(
                ENFORCE_BYTES.as_ptr(),
                (base + rva_enforce) as *mut u8,
                ENFORCE_BYTES.len(),
            );
            std::ptr::copy_nonoverlapping(HOOD_ENTRY.as_ptr(), (base + rva_hood) as *mut u8, HOOD_ENTRY.len());

            let mut old_prot = 0u32;
            assert_ne!(VirtualProtect(region, PAGE_SIZE, PAGE_EXECUTE_READ, &mut old_prot), 0);

            let fp = FirstPerson {
                text_lookup: Function { rva: rva_text, entry: TEXT_ENTRY, rip_relative: &[] },
                vis_check: Function { rva: rva_vis, entry: VIS_ENTRY, rip_relative: &[] },
                cond_attr_id_at: 0x200,
                input_call: FirstPersonCall { rva: rva_input, bytes: INPUT_BYTES },
                has_input_action: 0x300,
                cycle_call: FirstPersonCall { rva: rva_cycle, bytes: CYCLE_BYTES },
                cycle_view_mode: 0x400,
                enforce_call: FirstPersonCall { rva: rva_enforce, bytes: ENFORCE_BYTES },
                enforce_restrictions: 0x500,
                set_view_mode: 0x600,
                gameplay_director_ptr_at: 0x700,
                follow_vehicle_ptr_at: 0x800,
                is_hood_cam: Function { rva: rva_hood, entry: HOOD_ENTRY, rip_relative: &[] },
                attach_pos: Function { rva: rva_attach, entry: ATTACH_ENTRY, rip_relative: &[] },
                head_pos: 0x900,
                pitch_offset: 0xA00,
            };

            let err = install_with(&fp, base)
                .expect_err("attach_pos in FILE_MAP_READ view must fail VirtualProtect");
            assert!(
                matches!(err, DetourError::Protect(addr) if addr == ro_addr),
                "unexpected error: {err:?}"
            );

            // All 6 preceding patches must have been rolled back to their exact original bytes.
            assert_eq!(std::slice::from_raw_parts((base + rva_text) as *const u8, TEXT_ENTRY.len()), TEXT_ENTRY);
            assert_eq!(std::slice::from_raw_parts((base + rva_vis) as *const u8, VIS_ENTRY.len()), VIS_ENTRY);
            assert_eq!(std::slice::from_raw_parts((base + rva_input) as *const u8, INPUT_BYTES.len()), INPUT_BYTES);
            assert_eq!(std::slice::from_raw_parts((base + rva_cycle) as *const u8, CYCLE_BYTES.len()), CYCLE_BYTES);
            assert_eq!(
                std::slice::from_raw_parts((base + rva_enforce) as *const u8, ENFORCE_BYTES.len()),
                ENFORCE_BYTES
            );
            assert_eq!(std::slice::from_raw_parts((base + rva_hood) as *const u8, HOOD_ENTRY.len()), HOOD_ENTRY);
            assert_eq!(std::slice::from_raw_parts(ro.cast::<u8>(), ATTACH_ENTRY.len()), ATTACH_ENTRY);

            assert_all_addrs_zero();
            reset_runtime_state();
            assert_ne!(VirtualFree(region, 0, MEM_RELEASE), 0);
            assert_ne!(UnmapViewOfFile(ro), 0);
            assert_ne!(CloseHandle(mapping), 0);
        }
    }
}
