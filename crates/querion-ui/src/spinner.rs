use std::f32::consts::TAU;

use querion_render::{Quad, Rect, Rgba};

use crate::component::push_clipped;
use crate::theme::faded;
use querion_render::convert;

/// The steps of one turn of a spinner.
pub const SPINNER_STEPS: usize = 8;
/// The ring's width and a dot's, in line heights.
const RING: f32 = 0.6;
const DOT: f32 = 0.14;
/// The narrowest dot, in logical pixels.
const DOT_MIN: f32 = 1.5;
/// How much of the color the end of the tail keeps.
const TAIL: f32 = 0.15;

/// The width of a spinner in a line of text.
pub(crate) fn width(line_height: f32) -> f32 {
    (line_height * RING).round()
}

/// A ring of dots at `x` in the line at `y`: the one at `step` in
/// `color`, the ones behind it fading. Quads, since the fonts have no
/// glyphs for it and icons may be off.
pub(crate) fn draw(
    (x, y): (f32, f32),
    line_height: f32,
    step: usize,
    color: Rgba,
    clip: Rect,
    quads: &mut Vec<Quad>,
) {
    let size = width(line_height);
    let dot = (line_height * DOT).max(DOT_MIN);
    let radius = (size - dot) / 2.0;
    let center = (x + size / 2.0, y + line_height / 2.0);
    let steps = convert::f32_from_usize(SPINNER_STEPS);
    for n in 0..SPINNER_STEPS {
        let behind = (step + SPINNER_STEPS - n) % SPINNER_STEPS;
        let by = 1.0 - (1.0 - TAIL) * convert::f32_from_usize(behind) / (steps - 1.0);
        let (sin, cos) = (convert::f32_from_usize(n) / steps * TAU).sin_cos();
        let rect = Rect::new(
            center.0 + radius * sin - dot / 2.0,
            center.1 - radius * cos - dot / 2.0,
            dot,
            dot,
        );
        push_clipped(quads, rect, faded(color, by), clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Rgba = Rgba::rgb(255, 255, 255);

    fn dots(step: usize) -> Vec<Quad> {
        let mut quads = Vec::new();
        let clip = Rect::new(0.0, 0.0, 100.0, 100.0);
        draw((10.0, 10.0), 20.0, step, WHITE, clip, &mut quads);
        quads
    }

    #[test]
    fn the_head_is_bright_and_the_tail_fades_behind_it() {
        let quads = dots(2);
        assert_eq!(quads.len(), SPINNER_STEPS);
        let alphas: Vec<u8> = quads.iter().map(|quad| quad.color.0[3]).collect();
        assert_eq!(alphas[2], 255);
        assert!(alphas[1] > alphas[0] && alphas[0] > alphas[7]);
        assert_eq!(alphas[3], alphas.iter().copied().min().unwrap_or_default());
    }

    #[test]
    fn a_turn_starts_at_the_top_and_stays_in_its_box() {
        let quads = dots(0);
        let size = width(20.0);
        assert!(quads[0].rect.y < quads[4].rect.y);
        for quad in &quads {
            assert!(quad.rect.x >= 9.99 && quad.rect.x + quad.rect.width <= 10.01 + size);
            assert!(quad.rect.y >= 10.0 && quad.rect.y + quad.rect.height <= 30.0);
        }
    }

    #[test]
    fn nothing_is_drawn_outside_the_clip() {
        let mut quads = Vec::new();
        draw(
            (10.0, 10.0),
            20.0,
            0,
            WHITE,
            Rect::new(0.0, 0.0, 5.0, 5.0),
            &mut quads,
        );
        assert_eq!(quads, []);
    }
}
