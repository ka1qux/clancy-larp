//! Programs of ours that were put right after packs with them were made.
//!
//! A pack is made once on the player's PC, which takes minutes, and has our own programs (`shaders/replace`) as they were then. A newer one of these
//! runs in the place of the pack's without a new pack: it binds what the pack's own binds ([`declared`]), so the pack's binding data holds for it.
//! Where the pack's code declares anything else, the pack's runs. A pack made later has them itself.
//!
//! What was put right:
//! * the sorting of tiles for projected decals, translated: with waves of 32 a tile of two objects, one in its upper and one in its lower half,
//!   was taken for one, and whole squares of 8 by 8 pixels lost their stains. Ours; its source is beside it in `shaders/programs`;
//!
//! * the masks of materials, from `shaders/replace`: the surface's specular colour by the game's own curve.
//!
//! The shadows of local lights ([`LAMPS`]), all seven programs of their atlas together: what the lighting reads there is the visibility itself, not its
//! root with the class beside it, which drew the edges of the tiles (`shadow_atlas_byte.hlsli`; origin: NOTICE.md). Their sources are the pack's, which
//! has them as they were: so `CLANCY_NATIVE_LAMP_SHADOWS=0` has the pack's own run.
//!
//! And one that a single kind of PC runs ([`ROUNDS_ON_RADV`]): the program that works out animation graphs in rounds. On AMD cards under
//! vkd3d-proton RADV can read old values between two rounds, which deforms faces; ours keeps the first 4096 words in group memory. Nobody
//! has seen the fault on another PC, and the pack's stays there. Its source is beside it in `shaders/programs`.
//!
//! And one more on a single kind of PC ([`TILED_SHADOWS`]): the sun's shadows by tiles, as the compiler leaves them without its own shortenings
//! (`-Od`, `.plain`). NVIDIA's drivers 616 to 620 run out of memory over the pack's on RTX 50 cards, and there are no shadows then; Clancy's other
//! engine has the same rule.
//!
//! And those that trace, on AMD's cards ([`RADEON`], [`LAMPS_ON_RADEON`]): in the form that keeps a ray without a place or a way from the card (`.sound`,
//! with `#include "sound_rays.hlsli"` before all else), which a pack has but [`LAMPS`] have not; and a wave knows its half of the group by the thread
//! it holds. They had that from a counter in the group's memory, which AMD's driver can add to twice: the rays then went from tiles that are not
//! there, and the card stopped. (Origin: NOTICE.md.) Two of the lamps' (`0e64f14fae060d04`, `96ccb14ef981fd85`) take
//! a tile's figures from all its lanes now, on every card: in the group's memory a lane could read before the others had added theirs, and the wrong
//! rays were sent, square by square.
//!
//! They are made with `dxc -T cs_6_6 -E main -HV 2021 -O3 -Qstrip_reflect -Qstrip_debug -DCLANCY_VIEW_HEAP_SIZE=1000000u -I shaders/replace`
//! from `shaders/replace/<hash>.compute.hlsl`, those with `.tabled` with `-DCLANCY_PACK_TABLES` too, those of [`LAMPS`] with
//! `-DCLANCY_NATIVE_PLAIN_LAMPS`, and `.no-rays` with `#include "no_rays.hlsli"` before all else, as `crates/clancy-native-pack/build.rs` makes them.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::desc::Stage;
use super::driver_profile::NVIDIA;
use super::mfg::{Arch, classify_adapter_description};

const AMD: u32 = 0x1002;

/// Compute programs by hash, each in the forms a pack may have it in.
static RENEWED: [(u64, &[&[u8]]); 2] = [
    (0x0e90_505e_ff27_4aa4, &[include_bytes!("../../shaders/programs/0e90505eff274aa4.dxil")]),
    (0xf0c9_1b4d_2578_f5bf, &[include_bytes!("../../shaders/programs/f0c91b4d2578f5bf.tabled.dxil"), include_bytes!("../../shaders/programs/f0c91b4d2578f5bf.dxil")]),
];

/// For AMD cards under Wine alone. (Of the size of a wave it asks nothing: it goes by the group's own numbers, and has no operation on waves.)
static ROUNDS_ON_RADV: (u64, &[&[u8]]) = (0x0aa7_9340_9479_4dbf, &[include_bytes!("../../shaders/programs/0aa7934094794dbf.dxil")]);

/// For RTX 50 cards with NVIDIA's drivers 616 to 620 alone: the pack's, compiled with `-Od`.
static TILED_SHADOWS: Program = (0x191e_caed_66ee_a3b1, &[include_bytes!("../../shaders/programs/191ecaed66eea3b1.plain.dxil")]);

/// For NVIDIA's cards on Windows alone, and not where the driver makes it wrong ([`sun_holds`]).
static SUN_ON_NVIDIA: Program = (0xab54_55fc_6abb_804f, &[include_bytes!("../../shaders/programs/ab5455fc6abb804f.dxil")]);

macro_rules! lamps {
    ($($hash:literal $name:literal: $one:literal, $other:literal);* $(;)?) => {
        [$(($hash, &[
            include_bytes!(concat!("../../shaders/programs/", $name, $one, ".dxil")),
            include_bytes!(concat!("../../shaders/programs/", $name, $other, ".dxil")),
        ])),*]
    };
}

/// The programs of the lamps' shadow atlas. One of the pack's among these would write what the others do not read: all or none.
static LAMPS: [(u64, &[&[u8]]); 7] = lamps! {
    0x96cc_b14e_f981_fd85 "96ccb14ef981fd85": "", ".no-rays";
    0x0e64_f14f_ae06_0d04 "0e64f14fae060d04": "", ".no-rays";
    0x002e_93a6_cc2a_a355 "002e93a6cc2aa355": "", ".no-rays";
    0xdbdb_f362_9872_7135 "dbdbf36298727135": "", ".no-rays";
    0x07c9_3bfb_77fe_cebb "07c93bfb77fecebb": "", ".no-rays";
    0xb1eb_5db3_61c1_0621 "b1eb5db361c10621": ".tabled", "";
    0xc078_2359_1d4c_66c0 "c07823591d4c66c0": ".tabled", "";
};

macro_rules! guarded {
    ($($hash:literal $name:literal $other:literal);* $(;)?) => {
        [$(($hash, &[
            include_bytes!(concat!("../../shaders/programs/", $name, ".sound.dxil")),
            include_bytes!(concat!("../../shaders/programs/", $name, $other, ".dxil")),
        ])),*]
    };
}

/// For AMD's cards: the programs of the probes and the reflections that trace in two waves to a group, and the lamps' shadows of every other pixel.
static RADEON: [Program; 9] = guarded! {
    0x0f93_82de_7390_1605 "0f9382de73901605" ".no-rays";
    0x4e81_6e1e_f600_ddcf "4e816e1ef600ddcf" ".no-rays";
    0x559d_9f01_84e1_5fe3 "559d9f0184e15fe3" ".no-rays";
    0xbe1e_7049_f0bd_75d0 "be1e7049f0bd75d0" ".no-rays";
    0xc446_97c4_f620_d86e "c44697c4f620d86e" ".no-rays";
    0xca91_c139_2fd0_98a4 "ca91c1392fd098a4" ".no-rays";
    0xcaf9_6a32_2914_5fa6 "caf96a3229145fa6" ".no-rays";
    0xd5f6_125b_5272_3fc9 "d5f6125b52723fc9" ".no-rays";
    0xf76a_be01_1ea6_78b3 "f76abe011ea678b3" ".no-rays";
};

/// For AMD's cards: those of [`LAMPS`] that trace.
static LAMPS_ON_RADEON: [Program; 5] = guarded! {
    0x96cc_b14e_f981_fd85 "96ccb14ef981fd85" ".no-rays";
    0x0e64_f14f_ae06_0d04 "0e64f14fae060d04" ".no-rays";
    0x002e_93a6_cc2a_a355 "002e93a6cc2aa355" ".no-rays";
    0xdbdb_f362_9872_7135 "dbdbf36298727135" ".no-rays";
    0x07c9_3bfb_77fe_cebb "07c93bfb77fecebb" ".no-rays";
};

/// `CLANCY_NATIVE_LAMP_SHADOWS=0`: the pack's own programs of the lamps' shadows run.
fn plain_lamps() -> bool {
    static IS: OnceLock<bool> = OnceLock::new();
    *IS.get_or_init(|| {
        let is = !is_off(std::env::var("CLANCY_NATIVE_LAMP_SHADOWS").ok().as_deref());
        if !is {
            tracing::info!("PC renderer: the lamps' shadows are the pack's own (CLANCY_NATIVE_LAMP_SHADOWS=0)");
        }
        is
    })
}

fn is_off(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// The renderer's card is AMD's, and this is Wine.
static RADV: AtomicBool = AtomicBool::new(false);
/// The renderer's card is AMD's.
static IS_RADEON: AtomicBool = AtomicBool::new(false);
/// It is an RTX 50 with one of the drivers [`TILED_SHADOWS`] is for.
static SHORT_OF_MEMORY: AtomicBool = AtomicBool::new(false);
/// The renderer's card and its driver are such that [`SUN_ON_NVIDIA`] runs.
static SUN: AtomicBool = AtomicBool::new(false);

/// Says what the renderer draws with: the maker of its card, its name and driver (as Windows counts them), and whether this is Wine. Before the first
/// program is asked for.
pub(super) fn drawn_with(vendor: u32, name: &str, driver: u64, wine: bool) {
    let short = vendor == NVIDIA && !wine && super::mfg::classify_adapter_description(name) == super::mfg::Arch::Blackwell && runs_out(driver);
    SHORT_OF_MEMORY.store(short, Relaxed);
    if short {
        tracing::info!("PC renderer: an RTX 50 with one of the drivers 616 to 620: the sun's shadows run in the form these can compile");
    }
    IS_RADEON.store(vendor == AMD, Relaxed);
    RADV.store(is_radv(vendor, wine), Relaxed);
    if is_radv(vendor, wine) {
        tracing::info!("PC renderer: an AMD card under Wine: the animation graphs' program is our own");
    }
    SUN.store(sun_holds(vendor, name, driver, wine), Relaxed);
}

/// Whether an NVIDIA driver is one of 616.00 to 620.99 (32.0.16.1692 is 616.92).
fn runs_out(driver: u64) -> bool {
    let (build, revision) = ((driver >> 16 & 0xffff) as u32, (driver & 0xffff) as u32);
    revision < 10_000 && (61_600..62_100).contains(&(build % 10 * 10_000 + revision))
}

fn is_radv(vendor: u32, wine: bool) -> bool {
    vendor == AMD && wine
}

/// NVIDIA's compiler of the drivers 616 to 620 makes this program wrong for Blackwell cards.
/// Under Wine another compiler makes it, and nobody has looked.
fn sun_holds(vendor: u32, name: &str, driver: u64, wine: bool) -> bool {
    // (32.0.16.2147 is NVIDIA's 621.47.)
    let (build, revision) = (driver >> 16 & 0xffff, driver & 0xffff);
    let wrong = driver == 0 || (61600..62100).contains(&(build % 10 * 10_000 + revision));
    vendor == NVIDIA && !wine && !(wrong && classify_adapter_description(name) == Arch::Blackwell)
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// A part of a program's container.
fn part<'a>(code: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let parts = word(code, 28)?.min(64) as usize;
    let part = (0..parts).filter_map(|i| word(code, 32 + 4 * i)).map(|at| at as usize).find(|&at| code.get(at..at + 4) == Some(name))?;
    code.get(part + 8..part + 8 + word(code, part + 4)? as usize)
}

/// Whether a program wants a card that traces rays out of it (`D3D_SHADER_REQUIRES_RAYTRACING_TIER_1_1`). A pack for a card without has none.
fn traces(code: &[u8]) -> bool {
    part(code, b"SFI0").and_then(|wants| word(wants, 0)).is_some_and(|wants| wants & 0x10_0000 != 0)
}

/// Kind, space, first and last register of everything a program declares to bind (the `PSV0` part of its container), in order.
fn declared(code: &[u8]) -> Option<Vec<[u32; 4]>> {
    let data = part(code, b"PSV0")?;
    let list = 4 + word(data, 0)? as usize;
    let count = word(data, list)? as usize;
    if count == 0 {
        return Some(Vec::new());
    }
    let size = word(data, list + 4)? as usize;
    let mut all = (0..count)
        .map(|n| {
            let at = list + 8 + n * size;
            Some([word(data, at)?, word(data, at + 4)?, word(data, at + 8)?, word(data, at + 12)?])
        })
        .collect::<Option<Vec<_>>>()?;
    all.sort_unstable();
    Some(all)
}

/// The newer code for program `hash`, of which a pack has `code`.
pub(super) fn of(hash: u64, stage: Stage, code: &[u8]) -> Option<&'static [u8]> {
    on(here(), hash, stage, code)
}

/// Another name when other programs of ours run in the place of the pack's: what was compiled of those before is of no use, and the pack's file says
/// nothing of it.
pub(super) fn named() -> super::compiled::Name {
    named_by(here())
}

type Program = (u64, &'static [&'static [u8]]);

/// Those for this PC.
fn here() -> impl Iterator<Item = &'static Program> {
    guarded(IS_RADEON.load(Relaxed), plain_lamps())
        .chain(all(RADV.load(Relaxed), plain_lamps()))
        .chain(SHORT_OF_MEMORY.load(Relaxed).then_some(&TILED_SHADOWS))
        .chain(SUN.load(Relaxed).then_some(&SUN_ON_NVIDIA))
}

/// Those for AMD's cards. They come before the others: the first of a hash is the one that runs.
fn guarded(radeon: bool, lamps: bool) -> impl Iterator<Item = &'static Program> {
    let lamps = (radeon && lamps).then_some(&LAMPS_ON_RADEON).into_iter().flatten();
    radeon.then_some(&RADEON).into_iter().flatten().chain(lamps)
}

/// Those that run in the place of the pack's.
fn all(radv: bool, lamps: bool) -> impl Iterator<Item = &'static Program> {
    RENEWED.iter().chain(radv.then_some(&ROUNDS_ON_RADV)).chain(lamps.then_some(&LAMPS).into_iter().flatten())
}

fn named_by<'a>(programs: impl Iterator<Item = &'a (u64, &'a [&'a [u8]])>) -> super::compiled::Name {
    use super::compiled::{NAMELESS, name};
    programs.fold(NAMELESS, |of, (hash, forms)| forms.iter().fold(name(of, &hash.to_le_bytes()), |of, form| name(of, blake3::hash(form).as_bytes())))
}

fn on(mut all: impl Iterator<Item = &'static Program>, hash: u64, stage: Stage, code: &[u8]) -> Option<&'static [u8]> {
    if stage != Stage::Compute {
        return None;
    }
    let forms = all.find(|r| r.0 == hash)?.1;
    let there = declared(code)?;
    forms.iter().copied().find(|new| declared(new).as_ref() == Some(&there) && (traces(code) || !traces(new)))
}

#[cfg(test)]
mod lamps;
#[cfg(test)]
mod leaves;
#[cfg(test)]
mod nearby;
#[cfg(test)]
mod rounds;
#[cfg(test)]
mod skin;
#[cfg(test)]
mod sun;
#[cfg(test)]
mod tiles;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_program_takes_the_place_of_one_that_binds_the_same() {
        for &(hash, forms) in all(false, true) {
            for (n, form) in forms.iter().enumerate() {
                assert!(form.starts_with(b"DXBC") && u32::from_le_bytes(form[24..28].try_into().unwrap()) as usize == form.len(), "{hash:016x}");
                assert!(!declared(form).unwrap().is_empty());
                // Each form for its own kind of pack, whatever else is in the code there.
                assert_eq!(of(hash, Stage::Compute, form).unwrap().as_ptr(), forms[n].as_ptr(), "{hash:016x}");
            }
            assert!(of(hash, Stage::Pixel, forms[0]).is_none());
        }
    }

    /// On an AMD card each runs in its guarded form, in the place of any the pack may have; on the others' nothing is new.
    #[test]
    fn an_amd_card_gets_the_guarded_form_of_what_traces() {
        let on_radeon = |hash, code| on(guarded(true, true).chain(all(false, true)), hash, Stage::Compute, code).map(<[u8]>::as_ptr);
        for &(hash, forms) in guarded(true, true) {
            assert!(traces(forms[0]) && !traces(forms[1]), "{hash:016x}");
            assert_eq!(on_radeon(hash, forms[0]), Some(forms[0].as_ptr()), "{hash:016x}");
            assert_eq!(on_radeon(hash, forms[1]), Some(forms[1].as_ptr()), "{hash:016x}");
        }
        for (hash, forms) in &LAMPS {
            let usual = LAMPS_ON_RADEON.iter().find(|new| new.0 == *hash);
            assert_eq!(usual.is_some(), traces(forms[0]), "{hash:016x}");
            assert_eq!(on_radeon(*hash, forms[0]), Some(usual.map_or(forms[0], |new| new.1[0]).as_ptr()), "{hash:016x}");
        }
        assert_eq!([guarded(true, false).count(), guarded(false, true).count(), guarded(false, false).count()], [9, 0, 0]);
        assert_eq!(named_by(guarded(false, true).chain(all(false, true))), named_by(all(false, true)));
        assert_ne!(named_by(guarded(true, true).chain(all(false, true))), named_by(all(false, true)));
    }

    /// The shadows of local lights trace. In a pack for a card without rays that program does not, and stays, though it may bind the same.
    #[test]
    fn a_program_that_traces_takes_no_place_of_one_that_does_not() {
        let tracing: Vec<_> = LAMPS.iter().filter(|(_, forms)| traces(forms[0])).collect();
        assert_eq!(tracing.len(), 5);
        for (hash, forms) in tracing {
            let mut without = forms[0].to_vec();
            let wants = part(&without, b"SFI0").unwrap().as_ptr() as usize - without.as_ptr() as usize;
            without[wants + 2] &= !0x10;
            assert!(!traces(&without) && declared(&without) == declared(forms[0]));
            // (With no ray it binds other things, which has the form for that kind of pack taken.)
            assert!(of(*hash, Stage::Compute, &without).is_none() && of(*hash, Stage::Compute, forms[0]).is_some(), "{hash:016x}");
        }
    }

    #[test]
    fn the_drivers_that_run_out_of_memory_are_known_by_their_number() {
        let version = |build: u64, revision: u64| 32 << 48 | build << 16 | revision;
        for (build, revision, is) in [(16, 1599, false), (16, 1600, true), (16, 1692, true), (16, 2099, true), (16, 2100, false), (16, 2147, false), (15, 9144, false), (0, 0, false)] {
            assert_eq!(runs_out(version(build, revision)), is, "{build} {revision}");
        }
        // One form, which binds something, and nobody gets it unless the card was said.
        let (hash, forms) = TILED_SHADOWS;
        assert!(!declared(forms[0]).unwrap().is_empty() && of(hash, Stage::Compute, forms[0]).is_none());
        assert!(on([&TILED_SHADOWS].into_iter(), hash, Stage::Compute, forms[0]).is_some());
        assert_ne!(named_by(all(false, true).chain([&TILED_SHADOWS])), named_by(all(false, true)));
    }

    #[test]
    fn the_graphs_program_is_ours_on_an_amd_card_under_wine_alone() {
        let (hash, forms) = ROUNDS_ON_RADV;
        for (vendor, wine, ours) in [(AMD, true, true), (AMD, false, false), (0x10de, true, false), (0x10de, false, false), (0x8086, true, false), (0, true, false)] {
            assert_eq!(is_radv(vendor, wine), ours, "{vendor:#x} {wine}");
            let new = on(all(is_radv(vendor, wine), true), hash, Stage::Compute, forms[0]);
            assert_eq!(new.map(<[u8]>::as_ptr), ours.then_some(forms[0].as_ptr()), "{vendor:#x} {wine}");
            // The others do not ask for the card.
            assert!(RENEWED.iter().all(|(hash, forms)| on(all(is_radv(vendor, wine), true), *hash, Stage::Compute, forms[0]).is_some()));
        }
        // Nobody has said which card it is (and none of these tests does): the pack's.
        assert!(of(hash, Stage::Compute, forms[0]).is_none());
        // Not where the pack's binds anything else, and not in another stage.
        assert!(on(all(true, true), hash, Stage::Compute, RENEWED[0].1[0]).is_none() && on(all(true, true), hash, Stage::Pixel, forms[0]).is_none());
    }

    /// What the converter's own binds in a pack for any card: the words, the constants of its table at a register, the tables' lists.
    #[test]
    fn the_graphs_program_binds_what_the_packs_does() {
        assert_eq!(declared(ROUNDS_ON_RADV.1[0]).unwrap(), [[2, 0, 0, 0], [2, 1, 128, 128], [4, 1, 252, 252]]);
    }

    /// On NVIDIA's Blackwell cards the drivers 616 to 620 are said to make it wrong: there, and wherever nobody has seen it, the pack's runs.
    #[test]
    fn the_suns_program_is_ours_on_nvidias_cards_with_a_driver_that_makes_it_right() {
        let of = |n: u64| 32 << 48 | (10 + n / 10_000) << 16 | n % 10_000;
        for (vendor, name, driver, wine, ours) in [
            (NVIDIA, "NVIDIA GeForce RTX 3060 Ti", of(62147), false, true),
            (NVIDIA, "NVIDIA GeForce RTX 3060 Ti", of(61742), false, true),
            (NVIDIA, "NVIDIA GeForce RTX 4070 Ti", of(61742), false, true),
            (NVIDIA, "NVIDIA RTX 5000 Ada Generation", of(61742), false, true),
            (NVIDIA, "NVIDIA GeForce RTX 5070", of(61599), false, true),
            (NVIDIA, "NVIDIA GeForce RTX 5070", of(61600), false, false),
            (NVIDIA, "NVIDIA GeForce RTX 5090 Laptop GPU", of(61742), false, false),
            (NVIDIA, "NVIDIA RTX PRO 6000 Blackwell Workstation Edition", of(62099), false, false),
            (NVIDIA, "NVIDIA GeForce RTX 5070", of(62100), false, true),
            // (A driver that does not say which it is.)
            (NVIDIA, "NVIDIA GeForce RTX 5070", 0, false, false),
            (NVIDIA, "NVIDIA GeForce RTX 3060 Ti", of(62147), true, false),
            (AMD, "AMD Radeon RX 9070 XT", of(62147), false, false),
            (0x8086, "Intel(R) Arc(TM) B580 Graphics", of(62147), false, false),
        ] {
            assert_eq!(sun_holds(vendor, name, driver, wine), ours, "{name} {driver:#x} {wine}");
        }
        let (hash, forms) = SUN_ON_NVIDIA;
        assert_eq!(on(std::iter::once(&SUN_ON_NVIDIA), hash, Stage::Compute, forms[0]).map(<[u8]>::as_ptr), Some(forms[0].as_ptr()));
        assert!(on(all(true, false), hash, Stage::Compute, forms[0]).is_none());
        // Nobody has said which card it is (and none of these tests does): the pack's.
        assert!(super::of(hash, Stage::Compute, forms[0]).is_none());
    }

    #[test]
    fn one_that_binds_anything_else_stays() {
        let (hash, forms) = RENEWED[0];
        let mut other = forms[0].to_vec();
        let part = other.windows(4).position(|w| w == b"PSV0").unwrap() + 8;
        let list = part + 4 + u32::from_le_bytes(other[part..part + 4].try_into().unwrap()) as usize;
        other[list + 8 + 8] ^= 1;
        assert!(of(hash, Stage::Compute, &other).is_none());
        assert!(of(hash, Stage::Compute, b"no container").is_none());
        assert!(of(hash ^ 1, Stage::Compute, forms[0]).is_none());
        for n in 0..forms[0].len().min(4096) {
            let _ = declared(&forms[0][..n]);
        }
    }

    /// The pack of this PC has every one of them in a form there is a newer one for.
    #[test]
    #[ignore = "needs the pack of the game's programs"]
    fn every_one_has_its_place_in_the_real_pack() {
        let pack = super::super::pack::Pack::open(&super::super::pack::tests::real()).unwrap();
        for &(hash, forms) in all(false, true) {
            let program = pack.program(hash, Stage::Compute).unwrap();
            assert!(forms.iter().any(|f| **f == program.code[..]), "{hash:016x}");
        }
        // (Whose this PC's card is nobody has said here: the pack's own come back, or the lamps' as above.)
        for (hash, forms) in guarded(true, true) {
            let code = &pack.program(*hash, Stage::Compute).unwrap().code;
            assert!(on(guarded(true, true), *hash, Stage::Compute, code).is_some_and(|new| new.as_ptr() == forms[0].as_ptr()), "{hash:016x}");
        }
    }
}
