//! Levels of detail that change in one step (`whole_details`, `CLANCY_WHOLE_DETAILS`; off unless the player turns it on).
//!
//! The engine goes from one level of detail of a thing to the next over some frames: of every four pixels one level is drawn on some and the other on the
//! rest. Upscalers show that as dots. Here a level is drawn whole from two pixels of the four on, and not at all below: with two each both are drawn, and the
//! nearer surface is seen. Something that goes or comes alone does so at once. What a program thins out by itself (trees, grass, hair) is not touched.
//! (Origin: NOTICE.md.)
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ON: AtomicBool = AtomicBool::new(false);

pub(crate) fn ask(on: bool) {
    ON.store(on, Relaxed);
}

/// The pixels of a draw, as [`super::engine::quad_pixels`] tells them, the way the player wants them.
pub(super) fn pixels(quad: Option<u32>) -> Option<u32> {
    if ON.load(Relaxed) { in_one_step(quad) } else { quad }
}

fn in_one_step(quad: Option<u32>) -> Option<u32> {
    match quad?.count_ones() {
        0 | 1 => Some(0),
        2 | 3 => None,
        // (All four, but not all samples of each: no change of detail.)
        _ => quad,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_levels_that_share_four_pixels_never_leave_a_hole() {
        for one in 0..16u32 {
            let drawn = [one, !one & 15].map(|quad| in_one_step(Some(quad)) != Some(0));
            assert!(drawn[0] || drawn[1], "{one:#06b}");
            assert_eq!(drawn[0] && drawn[1], one.count_ones() == 2);
        }
        assert_eq!([None, Some(15), Some(0b0111), Some(0b1000)].map(in_one_step), [None, Some(15), None, Some(0)]);
    }

    #[test]
    fn nothing_changes_unless_it_is_asked_for() {
        assert!((0..16).all(|quad| pixels(Some(quad)) == Some(quad)));
    }
}
