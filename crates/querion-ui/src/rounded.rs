use querion_render::{Corner, CornerAt, Quad, Rect, Rgba};

use crate::component::clipped;

/// The radius of a box's corners in logical pixels.
pub(crate) const CORNER: f32 = 8.0;

/// Which corners of a [`RoundedBox`] are rounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Corners([bool; 4]);

impl Corners {
    pub(crate) const ALL: Self = Self([true; 4]);
    pub(crate) const LEFT: Self = Self([true, false, true, false]);
    pub(crate) const RIGHT: Self = Self([false, true, false, true]);
    pub(crate) const TOP: Self = Self([true, true, false, false]);

    const fn index(at: CornerAt) -> usize {
        match at {
            CornerAt::TopLeft => 0,
            CornerAt::TopRight => 1,
            CornerAt::BottomLeft => 2,
            CornerAt::BottomRight => 3,
        }
    }

    pub(crate) const fn has(self, at: CornerAt) -> bool {
        self.0[Self::index(at)]
    }

    /// These corners with the one `at` rounded or not.
    pub(crate) const fn with(mut self, at: CornerAt, rounded: bool) -> Self {
        self.0[Self::index(at)] = rounded;
        self
    }
}

/// A box with some corners rounded by `radius`, at most half its
/// shorter side. Its quads are a corner square at each rounded corner,
/// transparent beyond its arc so what lies under the box shows there,
/// and plain rects for the rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RoundedBox {
    rect: Rect,
    radius: f32,
    corners: Corners,
}

impl RoundedBox {
    pub(crate) fn new(rect: Rect, radius: f32, corners: Corners) -> Self {
        let radius = radius.min(rect.width / 2.0).min(rect.height / 2.0).max(0.0);
        Self {
            rect,
            radius,
            corners,
        }
    }

    /// The whole box in `color`.
    pub(crate) fn fill(&self, quads: &mut Vec<Quad>, color: Rgba) {
        self.push(quads, self.rect, color);
    }

    /// `rect` in `color`, cut to the box: split at the corner squares,
    /// the parts inside a rounded one carrying its arc.
    pub(crate) fn push(&self, quads: &mut Vec<Quad>, rect: Rect, color: Rgba) {
        let Some(rect) = clipped(rect, self.rect) else {
            return;
        };
        let Self {
            rect: whole,
            radius,
            corners,
        } = *self;
        let rounded = |on: bool| on && radius > 0.0;
        let (top_left, top_right, bottom_left, bottom_right) = (
            rounded(corners.has(CornerAt::TopLeft)),
            rounded(corners.has(CornerAt::TopRight)),
            rounded(corners.has(CornerAt::BottomLeft)),
            rounded(corners.has(CornerAt::BottomRight)),
        );
        let (right, bottom) = (whole.x + whole.width, whole.y + whole.height);
        let left_cut = if top_left || bottom_left {
            whole.x + radius
        } else {
            whole.x
        };
        let right_cut = if top_right || bottom_right {
            right - radius
        } else {
            right
        };
        let mut plain = |x0: f32, y0: f32, x1: f32, y1: f32| {
            if let Some(part) = clipped(Rect::new(x0, y0, x1 - x0, y1 - y0), rect) {
                quads.push(Quad::new(part, color));
            }
        };
        plain(left_cut, whole.y, right_cut, bottom);
        for (x0, x1, top, low) in [
            (whole.x, left_cut, top_left, bottom_left),
            (right_cut, right, top_right, bottom_right),
        ] {
            if x1 > x0 {
                let y0 = if top { whole.y + radius } else { whole.y };
                let y1 = if low { bottom - radius } else { bottom };
                plain(x0, y0, x1, y1);
            }
        }
        for (on, at, x, y) in [
            (top_left, CornerAt::TopLeft, whole.x, whole.y),
            (top_right, CornerAt::TopRight, right - radius, whole.y),
            (bottom_left, CornerAt::BottomLeft, whole.x, bottom - radius),
            (
                bottom_right,
                CornerAt::BottomRight,
                right - radius,
                bottom - radius,
            ),
        ] {
            if !on {
                continue;
            }
            let square = Rect::new(x, y, radius, radius);
            if let Some(part) = clipped(square, rect) {
                quads.push(Quad {
                    corner: Some(Corner {
                        at,
                        square,
                        outside: Rgba::TRANSPARENT,
                    }),
                    ..Quad::new(part, color)
                });
            }
        }
    }
}

/// `rect` shrunk by `by` on every side.
pub(crate) fn inset(rect: Rect, by: f32) -> Rect {
    Rect::new(
        rect.x + by,
        rect.y + by,
        (rect.width - 2.0 * by).max(0.0),
        (rect.height - 2.0 * by).max(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOR: Rgba = Rgba::rgb(1, 2, 3);

    fn filled(rect: Rect, radius: f32, corners: Corners) -> Vec<Quad> {
        let mut quads = Vec::new();
        RoundedBox::new(rect, radius, corners).fill(&mut quads, COLOR);
        quads
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    fn assert_tiles(quads: &[Quad], rect: Rect) {
        for (n, a) in quads.iter().enumerate() {
            assert_eq!(clipped(a.rect, rect), Some(a.rect));
            for b in &quads[n + 1..] {
                assert!(!overlap(a.rect, b.rect), "{a:?} {b:?}");
            }
        }
        let area: f32 = quads
            .iter()
            .map(|quad| quad.rect.width * quad.rect.height)
            .sum();
        assert!((area - rect.width * rect.height).abs() < 1e-3, "{area}");
    }

    fn corners(quads: &[Quad]) -> Vec<(CornerAt, Rect, Rect)> {
        quads
            .iter()
            .filter_map(|quad| {
                let corner = quad.corner?;
                assert_eq!(corner.outside, Rgba::TRANSPARENT);
                Some((corner.at, corner.square, quad.rect))
            })
            .collect()
    }

    #[test]
    fn a_rounded_box_has_four_corners_and_strips_that_tile_it() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        let quads = filled(rect, 8.0, Corners::ALL);
        let squares = [
            (CornerAt::TopLeft, Rect::new(10.0, 20.0, 8.0, 8.0)),
            (CornerAt::TopRight, Rect::new(102.0, 20.0, 8.0, 8.0)),
            (CornerAt::BottomLeft, Rect::new(10.0, 62.0, 8.0, 8.0)),
            (CornerAt::BottomRight, Rect::new(102.0, 62.0, 8.0, 8.0)),
        ];
        assert_eq!(
            corners(&quads),
            squares.map(|(at, square)| (at, square, square))
        );
        assert_eq!(
            quads[..3].iter().map(|quad| quad.rect).collect::<Vec<_>>(),
            [
                Rect::new(18.0, 20.0, 84.0, 50.0),
                Rect::new(10.0, 28.0, 8.0, 34.0),
                Rect::new(102.0, 28.0, 8.0, 34.0),
            ]
        );
        assert_tiles(&quads, rect);
    }

    #[test]
    fn a_radius_past_half_the_box_is_clamped() {
        let quads = filled(Rect::new(0.0, 0.0, 10.0, 6.0), 8.0, Corners::ALL);
        let squares: Vec<Rect> = corners(&quads)
            .into_iter()
            .map(|(_, square, _)| square)
            .collect();
        assert_eq!(
            squares,
            [
                Rect::new(0.0, 0.0, 3.0, 3.0),
                Rect::new(7.0, 0.0, 3.0, 3.0),
                Rect::new(0.0, 3.0, 3.0, 3.0),
                Rect::new(7.0, 3.0, 3.0, 3.0),
            ]
        );
        assert_tiles(&quads, Rect::new(0.0, 0.0, 10.0, 6.0));
    }

    #[test]
    fn only_the_chosen_corners_are_rounded() {
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        let quads = filled(rect, 8.0, Corners::RIGHT);
        let at: Vec<CornerAt> = corners(&quads).into_iter().map(|(at, ..)| at).collect();
        assert_eq!(at, [CornerAt::TopRight, CornerAt::BottomRight]);
        assert_eq!(quads[0], Quad::new(Rect::new(0.0, 0.0, 92.0, 50.0), COLOR));
        assert_tiles(&quads, rect);
        let quads = filled(rect, 8.0, Corners::TOP);
        let at: Vec<CornerAt> = corners(&quads).into_iter().map(|(at, ..)| at).collect();
        assert_eq!(at, [CornerAt::TopLeft, CornerAt::TopRight]);
        assert_tiles(&quads, rect);
        let quads = filled(rect, 8.0, Corners::LEFT);
        let at: Vec<CornerAt> = corners(&quads).into_iter().map(|(at, ..)| at).collect();
        assert_eq!(at, [CornerAt::TopLeft, CornerAt::BottomLeft]);
        assert_tiles(&quads, rect);
    }

    #[test]
    fn a_rect_across_a_corner_square_is_split_at_its_edges() {
        let rounded = RoundedBox::new(Rect::new(0.0, 0.0, 100.0, 50.0), 8.0, Corners::RIGHT);
        let row = Rect::new(-10.0, 40.0, 200.0, 20.0);
        let mut quads = Vec::new();
        rounded.push(&mut quads, row, COLOR);
        assert_eq!(
            corners(&quads),
            [(
                CornerAt::BottomRight,
                Rect::new(92.0, 42.0, 8.0, 8.0),
                Rect::new(92.0, 42.0, 8.0, 8.0)
            )]
        );
        assert_tiles(&quads, Rect::new(0.0, 40.0, 100.0, 10.0));
        let mut quads = Vec::new();
        rounded.push(&mut quads, Rect::new(50.0, 0.0, 50.0, 4.0), COLOR);
        assert_eq!(
            corners(&quads),
            [(
                CornerAt::TopRight,
                Rect::new(92.0, 0.0, 8.0, 8.0),
                Rect::new(92.0, 0.0, 8.0, 4.0)
            )]
        );
        assert_tiles(&quads, Rect::new(50.0, 0.0, 50.0, 4.0));
    }

    #[test]
    fn a_rect_outside_the_box_pushes_nothing() {
        let rounded = RoundedBox::new(Rect::new(0.0, 0.0, 100.0, 50.0), 8.0, Corners::ALL);
        let mut quads = Vec::new();
        rounded.push(&mut quads, Rect::new(0.0, 60.0, 100.0, 20.0), COLOR);
        rounded.push(&mut quads, Rect::new(10.0, 10.0, 0.0, 20.0), COLOR);
        assert_eq!(quads, [] as [Quad; 0]);
    }

    #[test]
    fn inset_shrinks_every_side_and_stops_at_zero() {
        assert_eq!(
            inset(Rect::new(10.0, 20.0, 30.0, 40.0), 1.0),
            Rect::new(11.0, 21.0, 28.0, 38.0)
        );
        assert_eq!(
            inset(Rect::new(0.0, 0.0, 1.0, 1.0), 1.0),
            Rect::new(1.0, 1.0, 0.0, 0.0)
        );
    }
}
