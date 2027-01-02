//! The corners that some mesh programs give out, held within what a card can clip and divide.
//!
//! A corner may lie anywhere, but that clipping, the division by w and the viewport make no endless number and none that is no number is sure
//! only while x, y, z and w are within 3.402823466e34 of 0 (Microsoft's Direct3D 11.3 functional specification, 15.16.1). Windows' software
//! card is lost at one triangle with finite corners near 1e38. The programs here place things with bones or with a wind that are worked out
//! elsewhere, and give out such corners when those are old memory: each was the one a lost card stopped at, more than once. That these corners
//! are why it stopped is not shown.
//!
//! A corner beyond the bound, endless or no number goes to one sound place far behind the plane z = 0, and its triangle is cut right at its
//! other corners: nothing of it is drawn. (With the place at z = -1 a part of it would be.) A sound corner keeps its bits.
//!
//! `CLANCY_NATIVE_SHADER_CORNERS=0` leaves them as they are.

use super::bitcode::{Bin, Module, V, pred};

/// On AMD's cards: things bent by bones, and plants thrown up in a field (RX 7000); and behind them the other mesh programs an RX 7600 had begun and
/// not finished when it stopped.
const RADEONS: [u64; 14] = [
    0x5987_4b28_fd64_363d, 0xb092_3317_5cb8_6373, 0x0750_cb2d_975c_7563, 0xecfe_2f83_17bd_a619, 0xc568_7f9e_c968_48e8,
    0xb7a8_1f5b_96f4_ca93, 0xea3c_4866_d511_f59b, 0xea2e_adde_5509_0b27, 0xbad2_9c92_addf_a881, 0x8f69_0b0f_5dbb_ce02,
    0x6b57_e37f_e499_c6e7, 0x5cde_73a5_84c9_955a, 0x53a2_a19c_f91c_6088, 0x3595_cb5d_0495_7f19,
];

/// On NVIDIA's: a thing with bones and holes cut into it, in the lists where RTX 50 cards were lost, and its twin without the layers, which reads
/// the same bones.
const GEFORCES: [u64; 2] = [0x6ce7_85f9_a3e6_5af2, 0x6004_555f_2283_c316];

/// The bits of the largest number a corner may have, without its sign: the last one within 3.402823466e34.
const MOST: u32 = 0x78D1_B716;

/// Where a corner goes that has a larger one: 0, 0, -1e18 and 1. (Not 0 four times, for the card would divide by nought.)
const OUTSIDE: [u32; 4] = [0, 0, 0xDD5E_0B6B, 0x3F80_0000];

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| super::on_by_default(std::env::var("CLANCY_NATIVE_SHADER_CORNERS").ok().as_deref()))
}

fn listed(hash: u64, amd: bool, nvidia: bool) -> bool {
    amd && RADEONS.contains(&hash) || nvidia && GEFORCES.contains(&hash)
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: every program.
    pub(super) static ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the corners of program `hash` are held so on this host.
pub fn holds_corners(hash: u64) -> bool {
    #[cfg(test)]
    if ALL.get() {
        return true;
    }
    on() && listed(hash, super::host_amd(), super::host_nvidia())
}

/// The bits of a corner's x, y, z and w as they are where none is larger than [`MOST`], and [`OUTSIDE`] where one is.
///
/// Without its sign a float's bits are in the order of its size, with the endless one above every finite one and what is no number above that:
/// one compare of whole numbers finds all three. (Of floats it would not do: a card's compiler may take it that there is no endless number.)
pub(super) fn within(m: &mut Module, block: usize, corner: [V; 4]) -> [V; 4] {
    let (unsigned, most) = (m.i32(0x7FFF_FFFF), m.i32(MOST));
    let [x, y, z, w] = corner.map(|v| {
        let size = m.bin(block, Bin::And, v, unsigned);
        m.cmp(block, pred::IUGT, size, most)
    });
    let beyond = [y, z, w].into_iter().fold(x, |any, one| m.bin(block, Bin::Or, any, one));
    std::array::from_fn(|k| {
        let outside = m.i32(OUTSIDE[k]);
        m.select(block, beyond, outside, corner[k])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bound_is_the_last_number_within_what_is_named() {
        const NAMED: f64 = 3.402_823_466e34;
        assert!(f64::from(f32::from_bits(MOST)) <= NAMED && f64::from(f32::from_bits(MOST + 1)) > NAMED);
        assert_eq!(OUTSIDE.map(f32::from_bits), [0.0, 0.0, -1.0e18, 1.0]);
        for wild in [f32::MAX, f32::INFINITY, f32::NAN, -f32::MAX, -f32::NAN, 1e35] {
            assert!(wild.to_bits() & 0x7FFF_FFFF > MOST, "{wild}");
        }
        for sound in [0.0, -0.0, 1e-40, -7.5, 1e30, -3.4e34] {
            assert!(f32::to_bits(sound) & 0x7FFF_FFFF <= MOST, "{sound}");
        }
    }

    #[test]
    fn each_maker_has_its_own_programs() {
        for (hash, amd) in RADEONS.map(|h| (h, true)).into_iter().chain(GEFORCES.map(|h| (h, false))) {
            assert_eq!([listed(hash, true, false), listed(hash, false, true), listed(hash, false, false)], [amd, !amd, false], "{hash:016x}");
        }
        assert!(!listed(1, true, true));
    }
}
