//! Hair of strands one drawn pixel wide where DLSS makes the picture, and no blur over it close by.
//!
//! The engine draws no strand narrower than two pixels of its own picture, thins them out by an even pattern of dots, and blurs all hair behind its
//! upscaler, for the dots of that one. DLSS makes soft hair with small waves of it. So the two programs that do it (`emit/strands.rs` in the converter)
//! are told here how wide a strand is to be at least, as a part of those two pixels. For the engine's own upscaler all stays as the title has it, and for
//! FSR and XeSS too unless the player asks for less (`fine_hair`, `CLANCY_FINE_HAIR`; with DLSS it takes the place of the one pixel). (Origin: NOTICE.md.)
//!
//! `CLANCY_PC_RENDER_HAIR=game`: the title's own way with each of them.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::upscaler::Who;

/// One pixel of two.
const NARROW: f32 = 0.5;

/// What the player asks for, as the bits of a number; nought: nothing.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// A strand is to be so much of two pixels wide at least; nought: the usual.
pub(crate) fn ask(part: f32) {
    ASKED.store(if part > 0.0 { part.clamp(NARROW, 1.0).to_bits() } else { 0 }, Relaxed);
}

/// The word both programs ask for: nought is the title's own way.
pub(super) fn strands() -> u32 {
    static GAMES: OnceLock<bool> = OnceLock::new();
    let games = *GAMES.get_or_init(|| as_the_game(std::env::var("CLANCY_PC_RENDER_HAIR").ok().as_deref()));
    word(games, super::upscaler::who_asked(), ASKED.load(Relaxed))
}

fn as_the_game(value: Option<&str>) -> bool {
    value.is_some_and(|v| ["game", "0", "off"].contains(&v.trim().to_ascii_lowercase().as_str()))
}

fn word(games: bool, who: Who, asked: u32) -> u32 {
    match who {
        _ if games => 0,
        Who::Own => 0,
        _ if asked != 0 => asked,
        Who::Dlss => NARROW.to_bits(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_has_the_say_with_every_upscaler_but_the_engines() {
        let asked = 0.75f32.to_bits();
        assert_eq!([Who::Dlss, Who::Fsr, Who::Xess, Who::Own].map(|who| word(false, who, asked)), [asked, asked, asked, 0]);
        assert_eq!(word(true, Who::Fsr, asked), 0);
    }

    #[test]
    fn strands_are_narrow_with_dlss_alone_and_one_word_brings_back_the_games() {
        assert_eq!(f32::from_bits(word(false, Who::Dlss, 0)), 0.5);
        assert_eq!([word(false, Who::Fsr, 0), word(false, Who::Own, 0), word(true, Who::Dlss, 0), word(true, Who::Fsr, 0)], [0; 4]);
        assert!(["game", " Game ", "0", "off"].into_iter().all(|v| as_the_game(Some(v))));
        assert!(![None, Some(""), Some("1"), Some("fine")].into_iter().any(as_the_game));
    }
}
