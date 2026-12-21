//! The other Xbox-layout pads' looks, drawn into the title's own Xbox Series
//! pictures, which the title alone has (its icon classes are named
//! `platform_xbsx`, Series 1.0.2.1).
//!
//! Xbox 360: A, B, X and Y become discs in the 360 pad's colours (green,
//! red, blue, yellow) with a white letter (black on yellow, where white does
//! not stand out), and View and Menu its Back and
//! Start, a plain disc with an arrow pointing left or right. The shoulders,
//! triggers, sticks and the direction pad keep the title's pictures, which
//! read alike on both pads.
//!
//! Steam Deck: the face buttons, View, Menu, sticks and direction pad are
//! laid out and drawn as on the Xbox pad, and keep the title's pictures; the
//! shoulders and triggers become tags reading L1, R1, L2 and R2, as the
//! Deck's own buttons are named.

use clancy_core::pad::PadControl;

use super::playstation::{Redraw, Side, redraw_as};
use super::{Glyph, Refusal};

/// The Xbox 360 pad's face buttons' colours.
const GREEN: [u8; 4] = [0x5D, 0xA8, 0x32, 0xFF];
const RED: [u8; 4] = [0xD9, 0x30, 0x2A, 0xFF];
const BLUE: [u8; 4] = [0x1E, 0x6F, 0xC8, 0xFF];
const YELLOW: [u8; 4] = [0xE0, 0xA0, 0x10, 0xFF];

fn redraw_360(controls: &'static [PadControl]) -> Option<Redraw> {
    use PadControl as C;
    Some(match controls {
        [C::A] => Redraw::Gem("A", GREEN),
        [C::B] => Redraw::Gem("B", RED),
        [C::X] => Redraw::Gem("X", BLUE),
        [C::Y] => Redraw::Gem("Y", YELLOW),
        [C::View] => Redraw::Pointer(Side::Left),
        [C::Menu] => Redraw::Pointer(Side::Right),
        _ => return None,
    })
}

fn redraw_deck(controls: &'static [PadControl]) -> Option<Redraw> {
    use PadControl as C;
    Some(match controls {
        [C::LeftShoulder] => Redraw::Bumper("L1"),
        [C::RightShoulder] => Redraw::Bumper("R1"),
        [C::LeftTrigger] => Redraw::Trigger("L2"),
        [C::RightTrigger] => Redraw::Trigger("R2"),
        _ => return None,
    })
}

pub(super) fn xbox360(
    movie: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<Vec<u8>, Refusal> {
    redraw_as(movie, glyph, "ABXY", "Xbox 360", redraw_360)
}

pub(super) fn steam_deck(
    movie: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<Vec<u8>, Refusal> {
    redraw_as(movie, glyph, "LR12", "Steam Deck", redraw_deck)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts::playstation::tests::title_like;
    use clancy_formats::gfx::{Contour, Edge, Movie};

    // Each glyph has a distinct aspect ratio. Uniform scaling preserves it,
    // so bounds read from the serialized movie identify the actual label.
    fn width(c: char) -> f64 {
        0.3 + "ABXYLR12".find(c).unwrap() as f64 * 0.1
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

    fn assert_letter(movie: &Movie, id: u16, letter: char) {
        let shape = movie.shape_look(id).unwrap();
        let ratio = f64::from(shape.high.x - shape.low.x) / f64::from(shape.high.y - shape.low.y);
        assert!(
            (ratio - width(letter)).abs() < 0.01,
            "shape {id}: expected {letter}, got ratio {ratio}"
        );
    }

    #[test]
    fn xbox_360_face_buttons_are_coloured_discs_with_readable_letters() {
        let drawn = xbox360(&title_like(), &glyph).unwrap();
        let movie = Movie::parse(&drawn).unwrap();
        const WHITE: [u8; 4] = [0xFF; 4];
        const BLACK: [u8; 4] = [0, 0, 0, 0xFF];
        // Fixture icon n has its back shape at 100*n and its front at 100*n + 2.
        for (icon, letter, colour, letters) in
            [(30, 'A', GREEN, WHITE), (31, 'B', RED, WHITE), (32, 'X', BLUE, WHITE), (33, 'Y', YELLOW, BLACK)]
        {
            assert_eq!(movie.shape_look(100 * icon).unwrap().rgba, Some(colour), "icon {icon}");
            assert_eq!(movie.shape_look(100 * icon + 2).unwrap().rgba, Some(letters), "icon {icon}");
            assert_letter(&movie, 100 * icon + 2, letter);
        }
    }

    #[test]
    fn xbox_360_back_points_left_and_start_right() {
        let drawn = xbox360(&title_like(), &glyph).unwrap();
        let movie = Movie::parse(&drawn).unwrap();
        // The fixture's frame is the 1280-twip cell: its middle is at 640.
        let reach = |id: u16| {
            let arrow = movie.shape_look(id).unwrap();
            (640 - arrow.low.x, arrow.high.x - 640)
        };
        let (left, right) = reach(100 * 39 + 2); // View: Back
        assert!(left > right, "Back points left: {left} {right}");
        let (left, right) = reach(100 * 38 + 2); // Menu: Start
        assert!(right > left, "Start points right: {left} {right}");
    }

    #[test]
    fn xbox_360_keeps_the_titles_shoulders_triggers_sticks_and_pad() {
        let own = title_like();
        let drawn = xbox360(&own, &glyph).unwrap();
        let (original, movie) = (Movie::parse(&own).unwrap(), Movie::parse(&drawn).unwrap());
        for icon in [4, 8, 12, 16, 17, 25, 26, 34, 35, 36, 37, 58, 59] {
            for part in 0..3 {
                let id = 100 * icon + part;
                assert_eq!(movie.shape_look(id), original.shape_look(id), "shape {id}");
            }
        }
    }

    #[test]
    fn steam_deck_names_its_shoulders_and_triggers_l1_r1_l2_r2() {
        let own = title_like();
        let drawn = steam_deck(&own, &glyph).unwrap();
        let movie = Movie::parse(&drawn).unwrap();
        // A bumper's lettering is one shape, two characters wide.
        for icon in [34, 36] {
            let shape = movie.shape_look(100 * icon + 2).unwrap();
            assert_ne!(Some(shape), Movie::parse(&own).unwrap().shape_look(100 * icon + 2));
        }
        // Each trigger's two characters are distinct shapes, the letter first.
        for (icon, letter) in [(35, 'L'), (37, 'R')] {
            assert_letter(&movie, 100 * icon + 1, letter);
            assert_letter(&movie, 100 * icon + 2, '2');
        }
        // Everything else keeps the title's Xbox pictures.
        let original = Movie::parse(&own).unwrap();
        for icon in [4, 8, 12, 16, 17, 25, 26, 30, 31, 32, 33, 38, 39, 58, 59] {
            for part in 0..3 {
                let id = 100 * icon + part;
                assert_eq!(movie.shape_look(id), original.shape_look(id), "shape {id}");
            }
        }
    }

    #[test]
    fn an_unavailable_letter_leaves_that_button_intact() {
        let own = title_like();
        let drawn = xbox360(&own, &|c| if c == 'A' { None } else { glyph(c) }).unwrap();
        let original = Movie::parse(&own).unwrap();
        let movie = Movie::parse(&drawn).unwrap();
        assert_eq!(movie.shape_look(3002), original.shape_look(3002));
        assert_ne!(movie.shape_look(3102), original.shape_look(3102));
    }
}
