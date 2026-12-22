//! Xbox 360 colored face button prompts (green A, red B, blue X, yellow Y)
//! in the title's button frames.

use clancy_core::pad::PadControl;

use super::playstation::{Redraw, redraw_as};
use super::{Glyph, Refusal};

fn redraw(controls: &'static [PadControl]) -> Option<Redraw> {
    use PadControl as C;
    Some(match controls {
        [C::A] => Redraw::ColoredFace {
            label: "A",
            disc: [0x4C, 0xB8, 0x48, 0xFF],
            ink: [0x14, 0x24, 0x14, 0xFF],
        },
        [C::B] => Redraw::ColoredFace {
            label: "B",
            disc: [0xE0, 0x3C, 0x31, 0xFF],
            ink: [0xFF, 0xFF, 0xFF, 0xFF],
        },
        [C::X] => Redraw::ColoredFace {
            label: "X",
            disc: [0x2D, 0x8C, 0xF0, 0xFF],
            ink: [0xFF, 0xFF, 0xFF, 0xFF],
        },
        [C::Y] => Redraw::ColoredFace {
            label: "Y",
            disc: [0xF2, 0xC9, 0x22, 0xFF],
            ink: [0x22, 0x1C, 0x06, 0xFF],
        },
        _ => return None,
    })
}

pub(super) fn xbox360(
    movie: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<Vec<u8>, Refusal> {
    redraw_as(movie, glyph, "ABXY", "Xbox 360", redraw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts::playstation::tests::title_like;
    use clancy_formats::gfx::{Contour, Edge, Movie};

    fn width(c: char) -> f64 {
        0.3 + "ABXY".find(c).unwrap() as f64 * 0.1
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
    fn draws_classic_colored_xbox360_face_buttons_and_keeps_other_icons() {
        let own = title_like();
        let drawn = xbox360(&own, &glyph).unwrap();
        let movie = Movie::parse(&drawn).unwrap();
        let expected = [
            (30u16, [0x4C, 0xB8, 0x48, 0xFF], 'A'),
            (31, [0xE0, 0x3C, 0x31, 0xFF], 'B'),
            (32, [0x2D, 0x8C, 0xF0, 0xFF], 'X'),
            (33, [0xF2, 0xC9, 0x22, 0xFF], 'Y'),
        ];
        for (icon, disc, letter) in expected {
            let back = movie.shape_look(100 * icon).unwrap();
            assert_eq!(back.rgba, Some(disc), "icon {icon} disc color");
            let front = movie.shape_look(100 * icon + 2).unwrap();
            let ratio = f64::from(front.high.x - front.low.x) / f64::from(front.high.y - front.low.y);
            assert!((ratio - width(letter)).abs() < 0.01, "icon {icon} letter {letter}");
        }
        let original = Movie::parse(&own).unwrap();
        for icon in [4, 16, 25, 34, 35, 36, 37, 38, 39] {
            for part in 0..3 {
                let id = 100 * icon + part;
                assert_eq!(movie.shape_look(id), original.shape_look(id), "shape {id}");
            }
        }
    }
}
