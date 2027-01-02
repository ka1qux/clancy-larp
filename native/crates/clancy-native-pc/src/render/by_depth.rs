//! Pixels that a program leaves out, on AMD's RX 7000 cards.
//!
//! Such a card stops for good, once in some minutes or hours, at a draw of a mesh program whose pixel program leaves pixels out and reads many values:
//! no address it could not read, and nothing comes back until Windows takes the device away (0x887A0006). `discard` and a coverage of nothing both
//! stop it; a program that gives the pixels it drops a depth of 0, which the test against the depth throws away, does not.
//!
//! So a pack for these cards has such a form of every pixel program that leaves pixels out behind a mesh program (`clancy_native_pack::BY_DEPTH`,
//! `emit::with_kills_by_depth`), and it stands in the place of the usual one where the pipeline allows it ([`fits`]). The test becomes *greater*:
//! where nothing was drawn yet the depth is 0, which *greater or equal* would let pass. A pipeline that only tests and does not write (glass, decals)
//! stays as it is: there surfaces of one depth lie on each other.
//!
//! By itself only the programs of [`STOPPED`] run so: scenery that fades from one level of detail to the next. With *greater* a surface that lies
//! exactly on another one fails the test and stays black, as skin did over what was drawn before it, so not every program can have this form.
//! `CLANCY_NATIVE_KILL_BY_DEPTH=1` takes all of them, `0` none.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use super::desc::Graphics;
use super::pack::Pack;
use super::pipelines::{Pixel, Programs};
use super::values;

/// Whether a pixel of depth 0 fails in a pipeline with this state and does nothing there, and would be drawn with its own depth otherwise.
fn fits(g: &Graphics) -> bool {
    let d = &g.depth;
    let tests = d.DepthEnable.as_bool() && d.DepthWriteMask == D3D12_DEPTH_WRITE_MASK_ALL;
    let greater = matches!(d.DepthFunc, D3D12_COMPARISON_FUNC_GREATER | D3D12_COMPARISON_FUNC_GREATER_EQUAL);
    let quiet = !d.StencilEnable.as_bool() || [d.FrontFace, d.BackFace].iter().all(|f| f.StencilDepthFailOp == D3D12_STENCIL_OP_KEEP);
    // (A bias goes on the depth behind the program's back: what a program writes gets none.)
    let r = &g.rasterizer;
    let plain = r.DepthBias == 0 && r.SlopeScaledDepthBias == 0.0;
    let targets = &g.blend.RenderTarget[..if g.blend.IndependentBlendEnable.as_bool() { 8 } else { 1 }];
    let opaque = !g.blend.AlphaToCoverageEnable.as_bool() && targets.iter().all(|t| !t.BlendEnable.as_bool());
    tests && greater && quiet && plain && opaque && g.samples.Count <= 1
}

/// The pixel programs RX 7000 cards were seen to stop in, in players' reports. All leave pixels out for the change between two levels of detail.
const STOPPED: [u64; 9] = [
    0x271a_87c5_4ac6_48a5,
    0x6590_393e_d93f_f071,
    0x74d0_1663_4e50_b80e,
    0xa565_0efa_ef27_41c6,
    0xb564_0b10_7548_3a54,
    0xd42a_2d8a_9d2c_954a,
    0xedd1_598d_58e3_3e4f,
    0xee78_da68_6236_4ddd,
    0xf581_07b1_01e6_80fb,
];

/// Which programs leave their pixels out by the depth.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Takes {
    None,
    Stopped,
    All,
}

impl Takes {
    /// By what `CLANCY_NATIVE_KILL_BY_DEPTH` says.
    fn of(said: Option<&str>) -> Self {
        match said.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("1" | "on" | "true" | "all") => Self::All,
            Some("0" | "off" | "false") => Self::None,
            _ => Self::Stopped,
        }
    }

    fn has(self, pixel: u64) -> bool {
        self == Self::All || self == Self::Stopped && STOPPED.contains(&pixel)
    }
}

/// Takes what the card is spared into `programs` and their state: a word for the change, for the name the pipeline is kept under.
pub(super) fn spare(pack: &Pack, programs: &mut Programs, state: Option<&mut Graphics>) -> &'static str {
    static TAKES: OnceLock<Takes> = OnceLock::new();
    let takes = *TAKES.get_or_init(|| Takes::of(std::env::var("CLANCY_NATIVE_KILL_BY_DEPTH").ok().as_deref()));
    spare_with(pack, programs, state, takes)
}

/// [`spare`] with its switch. (Which card it is stands in the pack: no other's has such forms.)
fn spare_with(pack: &Pack, programs: &mut Programs, state: Option<&mut Graphics>, takes: Takes) -> &'static str {
    let (Some(g), Pixel::Of(pixel)) = (state, &mut programs.pixel) else { return "" };
    let mesh = programs.first.stage == super::desc::Stage::Mesh;
    let form = (takes.has(pixel.hash) && mesh && fits(g)).then(|| pack.by_depth(pixel.hash, pixel.stage)).flatten();
    // (Beside a mesh program that hands on too much stand the joined forms, of which there are none by the depth.)
    let form = form.filter(|code| {
        let both = values::handed_on(&programs.first.code).and_then(|handed| Ok((handed, values::taken(code)?)));
        both.is_ok_and(|(handed, taken)| values::misfit(&handed, &taken, true).is_none())
    });
    if let Some(code) = form {
        if let Some(n) = STOPPED.iter().position(|&p| p == pixel.hash) {
            static TOLD: AtomicU32 = AtomicU32::new(0);
            if TOLD.fetch_or(1 << n, Relaxed) & 1 << n == 0 {
                tracing::info!("PC renderer: pixel {:016x} leaves pixels out by their depth: RX 7000 cards stop where it discards them", pixel.hash);
            }
        }
        pixel.code = code;
        g.depth.DepthFunc = D3D12_COMPARISON_FUNC_GREATER;
        "by depth"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests;
