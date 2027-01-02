//! Fast wheels whose rims are fitted the other way round, as most right-hand ones are, turn the way the car goes, build 1.0.2.1 only
//! (`CLANCY_WHEEL_TURN`, on unless `0` or `off`).
//!
//! What the title tells the renderer of a wheel's turn since the last frame, for its blur, it holds to a most, for a fast wheel would seem to stand or to turn
//! back. The direction of that is the wheel's own about the vehicle's axle, but it is used about the axle of the part, which for a rim fitted the other
//! way round points the other way: such a rim is told to turn backward. Here the direction is turned round where the two axles point apart.
//!
//! (Origin: native/NOTICE.md.)
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::*};

const SWITCH: &str = "CLANCY_WHEEL_TURN";

/// The call that has a vehicle's wheels put in their places, and the one in there that holds a part's turn to the most.
const PLACED: (usize, [u8; 5]) = (0x4F4_7A55, [0xE8, 0x76, 0x01, 0x00, 0x00]);
const HELD: (usize, [u8; 5]) = (0x4F4_9237, [0xE8, 0x34, 0x07, 0x00, 0x00]);
const PLACE: usize = PLACED.0 + 5 + 0x176;
const HOLD: usize = HELD.0 + 5 + 0x734;
const _: () = assert!(PLACE == 0x4F4_7BD0 && HOLD == 0x4F4_9970);
/// In a vehicle: its axle, the first row of its matrix.
const AXLE: usize = 0x40;

type Axis = [f32; 3];
type Place = extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type Hold = extern "system" fn(*const Axis, usize, usize, usize, usize, f32) -> f32;

static BASE: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// The axle of the vehicle whose wheels this thread is putting in place; nothing without one.
    static VEHICLE: Cell<Axis> = const { Cell::new([0.0; 3]) };
}

#[allow(clippy::too_many_arguments)]
extern "system" fn place(wheels: usize, a: usize, vehicle: usize, b: usize, c: usize, d: usize, e: usize, f: usize, g: usize, h: usize) -> usize {
    // SAFETY: the title's own vehicle, whose matrix it reads too, and its function with its own arguments.
    unsafe {
        let axle = if vehicle == 0 { [0.0; 3] } else { ((vehicle + AXLE) as *const Axis).read_unaligned() };
        let before = VEHICLE.replace(axle);
        let done = std::mem::transmute::<usize, Place>(BASE.load(Acquire) + PLACE)(wheels, a, vehicle, b, c, d, e, f, g, h);
        VEHICLE.set(before);
        done
    }
}

/// The turn about the axle `own`, of one about the axle `vehicle`.
fn about(own: Axis, vehicle: Axis, turn: f32) -> f32 {
    let same: f32 = own.iter().zip(vehicle).map(|(own, vehicle)| own * vehicle).sum();
    if same < 0.0 { -turn } else { turn }
}

extern "system" fn hold(axle: *const Axis, y: usize, z: usize, last_y: usize, last_z: usize, turn: f32) -> f32 {
    // SAFETY: the title's own axle, on its stack, and its function with its own arguments.
    unsafe {
        let turn = about(axle.read(), VEHICLE.get(), turn);
        std::mem::transmute::<usize, Hold>(BASE.load(Acquire) + HOLD)(axle, y, z, last_y, last_z, turn)
    }
}

/// Puts both in place in the image at `base`, if it is the build above. Called before the title runs.
pub(super) fn install(blake3_hex: &str, base: usize) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !blake3_hex.eq_ignore_ascii_case(crate::title::BUILD) || ONCE.set(()).is_err() {
        return;
    }
    if !super::stays_on(SWITCH) {
        return tracing::info!("wheel turn: left as the game has it ({SWITCH})");
    }
    BASE.store(base, Release);
    // (Either alone changes nothing: without the first there is no vehicle's axle to compare with.)
    let calls = [(HELD, hold as *const () as usize), (PLACED, place as *const () as usize)];
    // SAFETY: the retail image mapped at `base`, of which nothing runs yet; each call is compared, and what stands in has the signature of what it calls.
    match calls.into_iter().try_for_each(|(call, ours)| unsafe { clancy_native_loader::call_site(base + call.0, &call.1, ours) }) {
        Ok(()) => tracing::info!("wheel turn: rims fitted the other way round are told to turn the way the car goes ({SWITCH})"),
        Err(e) => tracing::warn!("wheel turn: left as it is ({SWITCH}): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rim_the_other_way_round_turns_the_other_way_about_its_own_axle() {
        let right = [0.6, 0.8, 0.0];
        assert_eq!(about(right, right, 2.0), 2.0);
        assert_eq!(about([-0.6, -0.8, 0.0], right, 2.0), -2.0);
        assert_eq!(about([-0.6, -0.8, 0.1], right, -2.0), 2.0);
        assert_eq!(about([-0.6, -0.8, 0.0], [0.0; 3], 2.0), 2.0, "no vehicle: as it was");
    }

    /// The title's own function that holds a turn to the most, from the player's copy, by its own call: a wheel that turned far more than that in a frame is
    /// told to have turned the way it rolls, and ours turns that round for an axle that points the other way. With `CLANCY_GAME_DIR`; skipped without.
    #[test]
    fn the_titles_calls_come_here() {
        let Some(file) = super::super::title_code::player_copy() else { return };
        if !super::super::title_exe::alone() {
            return;
        }
        let base = super::super::title_exe::laid_out(&file);
        install(crate::title::BUILD, base);
        for (at, was) in [PLACED, HELD] {
            // SAFETY: bytes of the program laid out.
            let now = unsafe { ((base + at) as *const [u8; 5]).read() };
            assert!(now[0] == 0xE8 && now != was, "{at:#x}");
        }
        #[repr(C, align(16))]
        struct Row([f32; 4]);
        // What the title has for the renderer's numbers: a picture's rows that see a wheel large, and the mark that a part may turn back.
        #[repr(C, align(16))]
        struct Seen([f32; 0x300 / 4]);
        let seen = Seen([0.3; 0x300 / 4]);
        // SAFETY: where the title has the address of that, and the most in degrees, for a thing far off and near; nothing of it runs.
        unsafe {
            ((base + 0x98C_1588) as *mut usize).write(&raw const seen as usize);
            ((base + 0x92C_76A0) as *mut [f32; 2]).write([45.; 2]);
        }
        let (y, z) = (Row([0., 1., 0., 0.]), Row([0., 0., 1., 0.]));
        let held = |own: f32, vehicle: f32, turn: f32| {
            VEHICLE.set([vehicle, 0., 0.]);
            let axle = Row([own, 0., 0., 0.]);
            let at = |row: &Row| row.0.as_ptr() as usize;
            hold(axle.0.as_ptr().cast(), at(&y), at(&z), at(&y), at(&z), turn)
        };
        for turn in [100., -100.] {
            let usual = held(1., 1., turn);
            // (It answers where the part was the frame before: an eighth of a turn back.)
            assert!((usual + turn.signum() * std::f32::consts::FRAC_PI_4).abs() < 1e-3, "{turn}: {usual}");
            assert_eq!([held(-1., 1., turn), held(-1., 0., turn), held(-1., -1., turn)], [-usual, usual, usual], "{turn}");
        }
    }
}
