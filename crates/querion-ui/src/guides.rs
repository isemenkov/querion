//! Tree guide parts and diagnostic connectors drawn as lines: straight
//! ones snapped to whole physical pixels, the last child's corner
//! rounded.

use querion_editor::Guide;
use querion_render::{Rect, Rgba, Shape};

/// A line's width in logical pixels, rounded to whole physical pixels.
const WIDTH: f32 = 1.0;
/// The last child's corner.
const RADIUS: f32 = 4.0;
/// How far a horizontal line stops short of the cell after the part.
const END_GAP: f32 = 1.0;
/// The distance of a cubic Bézier's control points from the ends of a
/// quarter circle of radius 1.
const KAPPA: f32 = 0.552_284_8;

/// Where a part is drawn: the left edge of its first cell, that cell's
/// right edge and the second cell's, and the row it is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cells {
    pub(crate) edges: [f32; 3],
    pub(crate) top: f32,
    pub(crate) height: f32,
}

/// The lines of one part, from a window of `scale` physical pixels per
/// logical one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pen {
    pub(crate) color: Rgba,
    pub(crate) scale: f32,
    pub(crate) clip: Rect,
}

impl Pen {
    /// The line's width: one logical pixel in whole physical pixels, one
    /// at least.
    fn width(self) -> f32 {
        let scale = self.scale.max(f32::EPSILON);
        (WIDTH * scale).round().max(1.0) / scale
    }

    /// The middle of a line of `width` near `at`, so its edges fall on
    /// physical pixel edges.
    fn snap(self, at: f32, width: f32) -> f32 {
        let scale = self.scale.max(f32::EPSILON);
        ((at - width / 2.0) * scale).round() / scale + width / 2.0
    }

    /// Draws `guide` in `cells`.
    pub(crate) fn draw(self, guide: Guide, cells: Cells, shapes: &mut Vec<Shape>) {
        let width = self.width();
        let [left, first, second] = cells.edges;
        let x = self.snap(f32::midpoint(left, first), width);
        let y = self.snap(cells.top + cells.height / 2.0, width);
        let bottom = cells.top + cells.height;
        let end = second - END_GAP;
        match guide {
            Guide::Past => {}
            Guide::Through => self.vertical(x, cells.top, bottom, width, shapes),
            Guide::Middle => {
                self.vertical(x, cells.top, bottom, width, shapes);
                self.horizontal(y, x + width / 2.0, end, width, shapes);
            }
            Guide::Last => {
                let radius = RADIUS.min(end - x).min(y - cells.top).max(0.0);
                self.vertical(x, cells.top, y - radius, width, shapes);
                self.corner((x, y), radius, width, shapes);
                self.horizontal(y, x + radius, end, width, shapes);
            }
        }
    }

    /// A line at `x` covering `top..bottom`, cut to the clip.
    fn vertical(self, x: f32, top: f32, bottom: f32, width: f32, shapes: &mut Vec<Shape>) {
        let clip = self.clip;
        if x < clip.x || x > clip.x + clip.width {
            return;
        }
        let (top, bottom) = (top.max(clip.y), bottom.min(clip.y + clip.height));
        if bottom - top < width {
            return;
        }
        shapes.push(Shape::Segment {
            from: (x, top + width / 2.0),
            to: (x, bottom - width / 2.0),
            width,
            color: self.color,
        });
    }

    /// A line at `y` covering `left..right`, cut to the clip.
    fn horizontal(self, y: f32, left: f32, right: f32, width: f32, shapes: &mut Vec<Shape>) {
        let clip = self.clip;
        if y < clip.y || y > clip.y + clip.height {
            return;
        }
        let (left, right) = (left.max(clip.x), right.min(clip.x + clip.width));
        if right - left < width {
            return;
        }
        shapes.push(Shape::Segment {
            from: (left + width / 2.0, y),
            to: (right - width / 2.0, y),
            width,
            color: self.color,
        });
    }

    /// The quarter circle of `radius` from above `(x, y)` to its right,
    /// left out unless it lies inside the clip.
    fn corner(self, (x, y): (f32, f32), radius: f32, width: f32, shapes: &mut Vec<Shape>) {
        let clip = self.clip;
        let inside = x >= clip.x
            && x + radius <= clip.x + clip.width
            && y - radius >= clip.y
            && y <= clip.y + clip.height;
        if radius <= 0.0 || !inside {
            return;
        }
        let bend = KAPPA * radius;
        shapes.push(Shape::Curve {
            from: (x, y - radius),
            c1: (x, y - radius + bend),
            c2: (x + radius - bend, y),
            to: (x + radius, y),
            width,
            color: self.color,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOR: Rgba = Rgba::rgb(1, 2, 3);

    fn pen(scale: f32) -> Pen {
        Pen {
            color: COLOR,
            scale,
            clip: Rect::new(0.0, 0.0, 100.0, 100.0),
        }
    }

    fn cells(top: f32) -> Cells {
        Cells {
            edges: [10.0, 18.0, 26.0],
            top,
            height: 20.0,
        }
    }

    fn drawn(pen: Pen, guide: Guide, cells: Cells) -> Vec<Shape> {
        let mut shapes = Vec::new();
        pen.draw(guide, cells, &mut shapes);
        shapes
    }

    fn segment(from: (f32, f32), to: (f32, f32), width: f32) -> Shape {
        Shape::Segment {
            from,
            to,
            width,
            color: COLOR,
        }
    }

    #[test]
    fn a_line_through_covers_the_row_on_whole_pixels() {
        assert_eq!(
            drawn(pen(1.0), Guide::Through, cells(0.0)),
            [segment((14.5, 0.5), (14.5, 19.5), 1.0)]
        );
        assert_eq!(
            drawn(pen(2.0), Guide::Through, cells(0.0)),
            [segment((14.0, 0.5), (14.0, 19.5), 1.0)]
        );
        let [Shape::Segment { from, width, .. }] = drawn(pen(1.5), Guide::Through, cells(0.0))[..]
        else {
            panic!("not one segment");
        };
        let left = (from.0 - width / 2.0) * 1.5;
        assert!((width * 1.5 - 2.0).abs() < 1e-4, "{width}");
        assert!((left - left.round()).abs() < 1e-4, "{left}");
        assert_eq!(drawn(pen(1.0), Guide::Past, cells(0.0)), []);
    }

    #[test]
    fn a_middle_child_branches_to_the_next_cell() {
        assert_eq!(
            drawn(pen(1.0), Guide::Middle, cells(0.0)),
            [
                segment((14.5, 0.5), (14.5, 19.5), 1.0),
                segment((15.5, 10.5), (24.5, 10.5), 1.0),
            ]
        );
    }

    #[test]
    fn the_last_child_turns_a_rounded_corner() {
        let shapes = drawn(pen(2.0), Guide::Last, cells(0.0));
        let bend = KAPPA * RADIUS;
        assert_eq!(
            shapes,
            [
                segment((14.0, 0.5), (14.0, 6.0 - 0.5), 1.0),
                Shape::Curve {
                    from: (14.0, 6.0),
                    c1: (14.0, 6.0 + bend),
                    c2: (18.0 - bend, 10.0),
                    to: (18.0, 10.0),
                    width: 1.0,
                    color: COLOR,
                },
                segment((18.5, 10.0), (24.5, 10.0), 1.0),
            ]
        );
    }

    #[test]
    fn lines_are_cut_to_the_clip_and_a_corner_outside_left_out() {
        let pen = Pen {
            clip: Rect::new(0.0, 15.0, 100.0, 100.0),
            ..pen(1.0)
        };
        assert_eq!(drawn(pen, Guide::Last, cells(0.0)), []);
        assert_eq!(
            drawn(pen, Guide::Through, cells(0.0)),
            [segment((14.5, 15.5), (14.5, 19.5), 1.0)]
        );
        let narrow = Pen {
            clip: Rect::new(20.0, 0.0, 100.0, 100.0),
            ..pen
        };
        assert_eq!(
            drawn(narrow, Guide::Middle, cells(20.0)),
            [segment((20.5, 30.5), (24.5, 30.5), 1.0)]
        );
    }
}
