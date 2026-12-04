//! The git log's graph column and ref badges, drawn as shapes.

use std::ops::Range;

use querion_editor::{CutKind, GraphRow, Half, LogView, RefKind, RowKind, RowSet};
use querion_render::{Rect, Rgba, Shape};

use crate::theme::Theme;

/// Left of the first lane.
pub(crate) const PADDING: f32 = 4.0;
/// One lane's width.
pub(crate) const LANE_WIDTH: f32 = 14.0;
const LINE_WIDTH: f32 = 2.0;
const DOT_RADIUS: f32 = 4.0;
const HEAD_RADIUS: f32 = 5.0;
const OUTLINE: f32 = 2.0;
const ARROW: f32 = 3.0;
/// Alpha of lines and dots off the highlighted ancestry.
const DIM: f32 = 0.35;
/// Alpha of a line whose commit is not in the log, at its end.
const FADE: f32 = 0.25;
const BADGE_RADIUS: f32 = 4.0;
/// Space a badge leaves above and below its text.
const BADGE_INSET: f32 = 2.0;

/// The graph column's width for `lanes` lanes, `PADDING` on each side.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub(crate) fn width(lanes: usize) -> f32 {
    2.0 * PADDING + LANE_WIDTH * lanes as f32
}

/// `color` with `by` of its alpha.
pub(crate) fn faded(color: Rgba, by: f32) -> Rgba {
    let [r, g, b, a] = color.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let a = (f32::from(a) * by).round().clamp(0.0, 255.0) as u8;
    Rgba::new(r, g, b, a)
}

/// The rows `lines` of `log`, row `lines.start` at `top`, each
/// `line_height` tall, lines first and dots over them; lines and dots
/// off `highlight` dimmed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    log: LogView<'_>,
    highlight: Option<&RowSet>,
    lines: Range<usize>,
    x: f32,
    top: f32,
    line_height: f32,
    theme: &Theme,
    shapes: &mut Vec<Shape>,
) {
    let lane_x = |lane: u8| x + PADDING + LANE_WIDTH * (f32::from(lane) + 0.5);
    let color = |index: u8| theme.git_lanes[usize::from(index) % theme.git_lanes.len()];
    let mut dots = Vec::new();
    let mut y = top;
    for n in lines {
        let Some(row) = log.graph_row(n) else {
            break;
        };
        let (mid, bottom) = (y + line_height / 2.0, y + line_height);
        let lit_edge = |edge| highlight.is_none_or(|set| set.contains_edge(edge));
        for segment in &row.segments {
            let (y0, y1) = match segment.half {
                Half::Top => (y, mid),
                Half::Bottom => (mid, bottom),
                Half::Through => (y, bottom),
            };
            let mut stroke = color(segment.color);
            if !lit_edge(segment.edge) {
                stroke = faded(stroke, DIM);
            }
            line(
                (lane_x(segment.from_lane), y0),
                (lane_x(segment.to_lane), y1),
                stroke,
                shapes,
            );
        }
        for cut in &row.cuts {
            let mut stroke = color(cut.color);
            if !lit_edge(cut.edge) {
                stroke = faded(stroke, DIM);
            }
            let cx = lane_x(cut.lane);
            match cut.kind {
                CutKind::Down => {
                    let end = mid + (bottom - mid) * 0.6;
                    line((cx, mid), (cx, end), stroke, shapes);
                    arrow(cx, end, stroke, shapes);
                }
                CutKind::Up => {
                    let start = y + (mid - y) * 0.4;
                    arrow(cx, start, stroke, shapes);
                    line((cx, start), (cx, mid), stroke, shapes);
                }
                CutKind::Fade => {
                    line((cx, mid), (cx, bottom), faded(stroke, FADE), shapes);
                }
            }
        }
        let lit = highlight.is_none_or(|set| u32::try_from(n).is_ok_and(|row| set.contains(row)));
        dots.push((row, mid, lit));
        y = bottom;
    }
    for (row, mid, lit) in dots {
        dot(
            row,
            (lane_x(row.lane), mid),
            color(row.color),
            lit,
            theme,
            shapes,
        );
    }
}

fn line(from: (f32, f32), to: (f32, f32), color: Rgba, shapes: &mut Vec<Shape>) {
    if (from.0 - to.0).abs() < f32::EPSILON {
        shapes.push(Shape::Segment {
            from,
            to,
            width: LINE_WIDTH,
            color,
        });
    } else {
        let bend = (to.1 - from.1) / 2.0;
        shapes.push(Shape::Curve {
            from,
            c1: (from.0, from.1 + bend),
            c2: (to.0, to.1 - bend),
            to,
            width: LINE_WIDTH,
            color,
        });
    }
}

/// A downward chevron with its tip at `(x, y)`.
fn arrow(x: f32, y: f32, color: Rgba, shapes: &mut Vec<Shape>) {
    for side in [-ARROW, ARROW] {
        shapes.push(Shape::Segment {
            from: (x + side, y - ARROW),
            to: (x, y),
            width: LINE_WIDTH,
            color,
        });
    }
}

fn dot(
    row: &GraphRow,
    center: (f32, f32),
    color: Rgba,
    lit: bool,
    theme: &Theme,
    shapes: &mut Vec<Shape>,
) {
    let color = if lit { color } else { faded(color, DIM) };
    match row.kind {
        RowKind::Normal => shapes.push(Shape::Circle {
            center,
            radius: DOT_RADIUS,
            ring: None,
            color,
        }),
        RowKind::Merge => {
            shapes.push(Shape::Circle {
                center,
                radius: DOT_RADIUS,
                ring: None,
                color: theme.gutter_background,
            });
            shapes.push(Shape::Circle {
                center,
                radius: DOT_RADIUS - LINE_WIDTH / 2.0,
                ring: Some(LINE_WIDTH),
                color,
            });
        }
        RowKind::Head => {
            shapes.push(Shape::Circle {
                center,
                radius: HEAD_RADIUS + OUTLINE,
                ring: None,
                color: theme.gutter_background,
            });
            shapes.push(Shape::Circle {
                center,
                radius: HEAD_RADIUS,
                ring: None,
                color,
            });
        }
    }
}

/// The fill of a ref badge.
#[must_use]
pub(crate) const fn badge_color(theme: &Theme, kind: RefKind) -> Rgba {
    match kind {
        RefKind::Head => theme.git_head,
        RefKind::Local => theme.git_branch,
        RefKind::Remote => theme.git_remote,
        RefKind::Tag => theme.git_tag,
    }
}

/// A badge under a ref's text spanning `x1..x2` on the row at `y`.
pub(crate) fn badge(x1: f32, x2: f32, y: f32, line_height: f32, color: Rgba) -> Shape {
    let pad = BADGE_INSET;
    Shape::RoundBox {
        rect: Rect::new(
            x1 - pad,
            y + pad,
            x2 - x1 + 2.0 * pad,
            line_height - 2.0 * pad,
        ),
        radius: BADGE_RADIUS,
        color,
    }
}
