//! Steam Deck prompts: L1/R1 shoulders, L2/R2 triggers, and L3/R3 stick clicks
//! while keeping ABXY face buttons and D-pad.

use clancy_core::pad::PadControl;

use super::playstation::{Redraw, redraw_as};
use super::{Glyph, Refusal};

fn redraw(controls: &'static [PadControl]) -> Option<Redraw> {
    use PadControl as C;
    Some(match controls {
        [C::LeftShoulder] => Redraw::Bumper("L1"),
        [C::RightShoulder] => Redraw::Bumper("R1"),
        [C::LeftTrigger] => Redraw::Trigger("L2"),
        [C::RightTrigger] => Redraw::Trigger("R2"),
        [C::LeftStick] => Redraw::Stick("L3"),
        [C::RightStick] => Redraw::Stick("R3"),
        _ => return None,
    })
}

pub(super) fn steamdeck(
    movie: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<Vec<u8>, Refusal> {
    redraw_as(movie, glyph, "LR123", "Steam Deck", redraw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts::playstation::tests::title_like;
    use clancy_formats::gfx::{Contour, Edge, Movie};

    fn width(c: char) -> f64 {
        0.3 + "LR123".find(c).unwrap() as f64 * 0.1
    }

    fn glyph(c: char) -> Option<Glyph> {
        let w = width(c);
        Some(Glyph {
            contours: vec![Contour {
                start: [0.0, 0.0],
                edges: [[w, 0.0], [w, 1.0], [0.0, 1.0], [0.0, 0.0]]
                    .map(Edge::Line)
                    .to_vec(),
            }],
            advance_ems: w + 0.1,
        })
    }

    #[test]
    fn draws_steam_deck_shoulders_triggers_and_sticks_and_keeps_abxy() {
        let own = title_like();
        let drawn = steamdeck(&own, &glyph).unwrap();
        let movie = Movie::parse(&drawn).unwrap();
        let original = Movie::parse(&own).unwrap();
        for icon in [34u16, 35, 36, 37, 16, 25] {
            assert_ne!(movie.shape_look(100 * icon + 2), original.shape_look(100 * icon + 2), "icon {icon}");
        }
        for icon in [30u16, 31, 32, 33, 38, 39] {
            for part in 0..3 {
                let id = 100 * icon + part;
                assert_eq!(movie.shape_look(id), original.shape_look(id), "shape {id}");
            }
        }
    }
}
