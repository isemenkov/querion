//! Code blocks drawn as boxes under the text, as wide as the text area
//! less their padding, with rounded corners and room in the gaps above
//! their first row and below their last. The drawn area is cut into
//! slices, each row and each gap unit, and each slice into disjoint
//! spans, one color each, so a pixel is filled once whatever the depth;
//! slices with the same spans and no corners merge into one quad per
//! span.

use glyph_editor::{CodeBlock, ROW_UNITS, ViewRow};
use glyph_render::{Corner, CornerAt, Quad, Rect, Rgba};

use crate::component::{clipped, push_clipped};

/// The radius of a box's corners in logical pixels, before
/// [`Place::radius`] clamps it.
const CORNER: f32 = 4.0;

/// The width of the rule beside the cursor's block.
const RULE_WIDTH: f32 = 2.0;

/// Where a view's rows are drawn.
pub(crate) struct Place<'a> {
    /// The drawn rows.
    pub(crate) rows: &'a [ViewRow],
    /// Each drawn row's top.
    pub(crate) ys: &'a [f32],
    /// The gap units above each drawn row: of blocks ending, of blocks
    /// starting.
    pub(crate) gaps: &'a [(usize, usize)],
    pub(crate) line_height: f32,
    /// The text area.
    pub(crate) clip: Rect,
    /// The x of the text's column zero, scrolled.
    pub(crate) origin: f32,
    pub(crate) cell: f32,
}

/// A box's left and right edge, and whether its left edge is cut off:
/// scrolled sideways past its indent, it runs on left of the text area.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Edge {
    left: f32,
    right: f32,
    cut: bool,
}

impl Place<'_> {
    /// Each block's edges, in the order of `blocks`: the left a cell
    /// before its indent, at least half a cell right of the block around
    /// it and never left of the text area; the right a cell in from the
    /// text area's right edge per depth.
    #[allow(clippy::cast_precision_loss)]
    fn edges(&self, blocks: &[CodeBlock]) -> Vec<Edge> {
        let mut edges: Vec<Edge> = Vec::with_capacity(blocks.len());
        let mut open: Vec<usize> = Vec::new();
        for (n, block) in blocks.iter().enumerate() {
            while open.last().is_some_and(|&outer| {
                let outer = &blocks[outer].lines;
                outer.start() > block.lines.start() || outer.end() < block.lines.end()
            }) {
                open.pop();
            }
            let indent = self.origin + block.indent as f32 * self.cell;
            let mut left = (indent - self.cell).max(self.clip.x);
            if let Some(&outer) = open.last() {
                left = left.max(edges[outer].left + self.cell / 2.0);
            }
            let right = self.clip.x + self.clip.width - block.depth.max(1) as f32 * self.cell;
            edges.push(Edge {
                left,
                right,
                cut: indent < self.clip.x - 0.01 && left <= self.clip.x,
            });
            open.push(n);
        }
        edges
    }

    /// The corner radius: [`CORNER`], at most a quarter of the line
    /// height (one gap unit) and half a cell, the least step between a
    /// box and the one around it, so a corner stays inside its parent.
    fn radius(&self) -> f32 {
        CORNER.min(self.line_height / 4.0).min(self.cell / 2.0)
    }

    /// The slices of the drawn rows, top down: each row's gap units,
    /// then the row.
    #[allow(clippy::cast_precision_loss)]
    fn slices(&self) -> Vec<Slice> {
        let unit = self.line_height / ROW_UNITS as f32;
        let mut out = Vec::with_capacity(self.rows.len());
        for (n, &y) in self.ys.iter().enumerate().take(self.rows.len()) {
            let (ends, starts) = self.gaps.get(n).copied().unwrap_or_default();
            let total = ends + starts;
            for k in 0..total {
                let at = if k < ends {
                    Unit::End(k)
                } else {
                    Unit::Start(total - 1 - k)
                };
                out.push(Slice {
                    y: y - (total - k) as f32 * unit,
                    height: unit,
                    row: n,
                    unit: Some((at, ends, starts)),
                });
            }
            out.push(Slice {
                y,
                height: self.line_height,
                row: n,
                unit: None,
            });
        }
        out
    }
}

/// A gap unit: the `n`th of the blocks ending above the row, from the
/// top, or of the blocks starting on it, from the row up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    End(usize),
    Start(usize),
}

/// A band of the drawn area: a row, or one gap unit above row `row`
/// with that gap's units of blocks ending and starting.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slice {
    y: f32,
    height: f32,
    row: usize,
    unit: Option<(Unit, usize, usize)>,
}

/// Whether `row` lies in `block`: its lines' text, and the virtual rows
/// above every line but the first.
fn covers(block: &CodeBlock, row: ViewRow) -> bool {
    match row {
        ViewRow::Line { line, .. } => block.lines.contains(&line),
        ViewRow::Virtual { line, .. } => *block.lines.start() < line && line <= *block.lines.end(),
    }
}

/// Whether `row` is the first row of `block`'s first line.
fn starts(block: &CodeBlock, row: ViewRow) -> bool {
    row == ViewRow::Line {
        line: *block.lines.start(),
        part: 0,
    }
}

/// The blocks each slice shows, by index into `blocks`. A row shows the
/// blocks covering it; a gap unit the blocks covering the rows on both
/// sides, and of the blocks ending above it or starting below it, the
/// outermost as many as the units of their kind reach it: a block whose
/// last line is another's first (`} else {`) does not end there, the
/// later block is drawn on its last row.
fn shown(blocks: &[CodeBlock], place: &Place<'_>, slice: &Slice, out: &mut Vec<usize>) {
    out.clear();
    let row = place.rows[slice.row];
    let Some((unit, ends, starts_n)) = slice.unit else {
        out.extend((0..blocks.len()).filter(|&n| covers(&blocks[n], row)));
        return;
    };
    let Some(&above) = slice.row.checked_sub(1).and_then(|n| place.rows.get(n)) else {
        return;
    };
    let mut ending: Vec<usize> = Vec::new();
    let mut starting: Vec<usize> = Vec::new();
    for (n, block) in blocks.iter().enumerate() {
        let (up, down) = (covers(block, above), covers(block, row));
        if up && down {
            out.push(n);
        } else if up
            && !blocks
                .iter()
                .any(|other| other.lines.start() == block.lines.end())
        {
            ending.push(n);
        } else if down && starts(block, row) {
            starting.push(n);
        }
    }
    let by_depth = |list: &mut Vec<usize>| list.sort_by_key(|&n| (blocks[n].depth, n));
    match unit {
        Unit::End(k) => {
            by_depth(&mut ending);
            out.extend(ending.iter().take(ends.saturating_sub(k)));
        }
        Unit::Start(d) => {
            by_depth(&mut starting);
            out.extend(starting.iter().take(starts_n.saturating_sub(d)));
        }
    }
    out.sort_unstable();
}

/// A row's spans: x from, x to and color.
type Spans = Vec<(f32, f32, Rgba)>;

/// The blocks a slice draws, outermost first: index, left and right.
type Chain = Vec<(usize, f32, f32)>;

/// The chain of the blocks `shown`, each cut to the one around it. Of
/// two blocks of one depth, the later one counts.
fn chain(blocks: &[CodeBlock], edges: &[Edge], shown: &[usize], chain: &mut Chain) {
    chain.clear();
    for &n in shown {
        let block = &blocks[n];
        while chain
            .last()
            .is_some_and(|&(at, _, _)| blocks[at].depth >= block.depth)
        {
            chain.pop();
        }
        let (mut left, mut right) = (edges[n].left, edges[n].right);
        if let Some(&(_, outer_left, outer_right)) = chain.last() {
            left = left.max(outer_left);
            right = right.min(outer_right);
        }
        if left >= right {
            continue;
        }
        chain.push((n, left, right));
    }
}

fn color_of(blocks: &[CodeBlock], colors: &[Rgba; 4], at: usize) -> Rgba {
    colors[(blocks[at].depth.max(1) - 1) % colors.len()]
}

/// The disjoint spans of a chain: each block's color from its left edge
/// to the next one's and from the next one's right edge to its own.
fn spans(blocks: &[CodeBlock], colors: &[Rgba; 4], chain: &Chain, out: &mut Spans) {
    out.clear();
    let color = |at| color_of(blocks, colors, at);
    for pair in chain.windows(2) {
        let ((outer, left, _), (_, inner_left, _)) = (pair[0], pair[1]);
        if inner_left > left {
            out.push((left, inner_left, color(outer)));
        }
    }
    if let Some(&(inner, left, right)) = chain.last() {
        out.push((left, right, color(inner)));
    }
    for pair in chain.windows(2).rev() {
        let ((outer, _, right), (_, _, inner_right)) = (pair[0], pair[1]);
        if right > inner_right {
            out.push((inner_right, right, color(outer)));
        }
    }
}

/// A rounded corner in a slice: which, the x of its square's left side
/// and the color beyond its arc.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SliceCorner {
    at: CornerAt,
    x: f32,
    outside: Rgba,
}

/// The corners of the chain's blocks in a slice: the top ones of blocks
/// not drawn in the slice above (on the first slice, of blocks starting
/// on it), the bottom ones of blocks not drawn in the slice below. None
/// at the bottom of the drawn rows, where blocks may go on, and none on
/// a left edge the text area cuts.
#[allow(clippy::too_many_arguments)]
fn corners(
    blocks: &[CodeBlock],
    edges: &[Edge],
    colors: &[Rgba; 4],
    chain: &Chain,
    (above, below): (Option<&Chain>, Option<&Chain>),
    first: ViewRow,
    radius: f32,
    out: &mut Vec<SliceCorner>,
) {
    out.clear();
    let drawn = |chain: &Chain, at: usize| chain.iter().any(|&(n, _, _)| n == at);
    for (k, &(at, left, right)) in chain.iter().enumerate() {
        let outside = if k == 0 {
            Rgba::TRANSPARENT
        } else {
            color_of(blocks, colors, chain[k - 1].0)
        };
        let top = above.map_or_else(|| starts(&blocks[at], first), |above| !drawn(above, at));
        let bottom = below.is_some_and(|below| !drawn(below, at));
        for (on, left_at, right_at) in [
            (top, CornerAt::TopLeft, CornerAt::TopRight),
            (bottom, CornerAt::BottomLeft, CornerAt::BottomRight),
        ] {
            if !on {
                continue;
            }
            if !edges[at].cut {
                out.push(SliceCorner {
                    at: left_at,
                    x: left,
                    outside,
                });
            }
            out.push(SliceCorner {
                at: right_at,
                x: right - radius,
                outside,
            });
        }
    }
    out.sort_by(|a, b| a.x.total_cmp(&b.x));
}

fn is_top(at: CornerAt) -> bool {
    matches!(at, CornerAt::TopLeft | CornerAt::TopRight)
}

/// The spans over `y..y + height`, each with the corner squares that lie
/// in it cut out and drawn as corner quads `radius` wide.
fn band(
    spans: &Spans,
    corners: &[SliceCorner],
    (y, height): (f32, f32),
    radius: f32,
    clip: Rect,
    quads: &mut Vec<Quad>,
) {
    for &(x1, x2, color) in spans {
        let mut from = x1;
        for corner in corners {
            if corner.x < from - 0.01 || corner.x + radius > x2 + 0.01 {
                continue;
            }
            let square = Rect::new(corner.x, y, radius, height);
            if clipped(square, clip) != Some(square) {
                continue;
            }
            push_clipped(
                quads,
                Rect::new(from, y, corner.x - from, height),
                color,
                clip,
            );
            quads.push(Quad {
                corner: Some(Corner {
                    at: corner.at,
                    radius,
                    outside: corner.outside,
                }),
                ..Quad::new(square, color)
            });
            from = corner.x + radius;
        }
        push_clipped(quads, Rect::new(from, y, x2 - from, height), color, clip);
    }
}

/// One slice's spans with its corners: a band a radius high at the top
/// and the bottom where it has corners there, at most half the slice
/// each, plain between.
fn rounded(
    spans: &Spans,
    corners: &[SliceCorner],
    (y, height): (f32, f32),
    radius: f32,
    clip: Rect,
    quads: &mut Vec<Quad>,
) {
    let (top, bottom): (Vec<SliceCorner>, Vec<SliceCorner>) =
        corners.iter().partition(|corner| is_top(corner.at));
    let reach = if !top.is_empty() && !bottom.is_empty() {
        radius.min(height / 2.0)
    } else {
        radius.min(height)
    };
    let from = if top.is_empty() { y } else { y + reach };
    let to = if bottom.is_empty() {
        y + height
    } else {
        y + height - reach
    };
    if !top.is_empty() {
        band(spans, &top, (y, reach), radius, clip, quads);
    }
    if to > from {
        band(spans, &[], (from, to - from), radius, clip, quads);
    }
    if !bottom.is_empty() {
        band(spans, &bottom, (to, reach), radius, clip, quads);
    }
}

/// The blocks' tints over the drawn rows and the gaps between them,
/// slices with the same spans and no corners in one quad per span.
pub(crate) fn tints(
    blocks: &[CodeBlock],
    place: &Place<'_>,
    colors: &[Rgba; 4],
    quads: &mut Vec<Quad>,
) {
    if blocks.is_empty() || place.rows.is_empty() {
        return;
    }
    let edges = place.edges(blocks);
    let radius = place.radius();
    let slices = place.slices();
    let mut drawn = Vec::new();
    let chains: Vec<Chain> = slices
        .iter()
        .map(|slice| {
            shown(blocks, place, slice, &mut drawn);
            let mut out = Vec::new();
            chain(blocks, &edges, &drawn, &mut out);
            out
        })
        .collect();
    let flush = |from: usize, to: usize, spans: &Spans, quads: &mut Vec<Quad>| {
        let y = slices[from].y;
        let height = slices[to - 1].y + slices[to - 1].height - y;
        band(spans, &[], (y, height), radius, place.clip, quads);
    };
    let mut run: Option<(usize, Spans)> = None;
    let (mut slice_spans, mut slice_corners) = (Vec::new(), Vec::new());
    for (n, slice) in slices.iter().enumerate() {
        spans(blocks, colors, &chains[n], &mut slice_spans);
        corners(
            blocks,
            &edges,
            colors,
            &chains[n],
            (n.checked_sub(1).map(|at| &chains[at]), chains.get(n + 1)),
            place.rows[0],
            radius,
            &mut slice_corners,
        );
        if slice_corners.is_empty() && run.as_ref().is_some_and(|(_, spans)| *spans == slice_spans)
        {
            continue;
        }
        if let Some((from, spans)) = run.take() {
            flush(from, n, &spans, quads);
        }
        if slice_corners.is_empty() {
            run = Some((n, slice_spans.clone()));
        } else {
            rounded(
                &slice_spans,
                &slice_corners,
                (slice.y, slice.height),
                radius,
                place.clip,
                quads,
            );
        }
    }
    if let Some((from, spans)) = run {
        flush(from, slices.len(), &spans, quads);
    }
}

/// A dashed rule [`RULE_WIDTH`] wide one pixel inside the left edge of
/// `cursor`, one of `blocks`: on each of its drawn rows one dash half a
/// line high, a quarter line down, so the dashes stay put as the view
/// scrolls.
pub(crate) fn rule(blocks: &[CodeBlock], cursor: &CodeBlock, place: &Place<'_>) -> Vec<Rect> {
    let Some(at) = blocks.iter().position(|block| block.lines == cursor.lines) else {
        return Vec::new();
    };
    let left = place.edges(blocks)[at].left + 1.0;
    place
        .rows
        .iter()
        .zip(place.ys)
        .filter(|&(&row, _)| covers(cursor, row))
        .map(|(_, &y)| {
            Rect::new(
                left,
                y + place.line_height / 4.0,
                RULE_WIDTH,
                place.line_height / 2.0,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLORS: [Rgba; 4] = [
        Rgba::new(1, 0, 0, 1),
        Rgba::new(2, 0, 0, 2),
        Rgba::new(3, 0, 0, 3),
        Rgba::new(4, 0, 0, 4),
    ];

    fn block(lines: std::ops::RangeInclusive<usize>, depth: usize, indent: usize) -> CodeBlock {
        CodeBlock {
            lines,
            depth,
            indent,
        }
    }

    fn lines(n: usize) -> Vec<ViewRow> {
        (0..n).map(|line| ViewRow::Line { line, part: 0 }).collect()
    }

    /// Rows 20 px apart with the gaps `gaps`, 5 px a unit.
    struct Drawn {
        rows: Vec<ViewRow>,
        ys: Vec<f32>,
        gaps: Vec<(usize, usize)>,
    }

    impl Drawn {
        #[allow(clippy::cast_precision_loss)]
        fn new(rows: Vec<ViewRow>, gaps: Vec<(usize, usize)>) -> Self {
            let mut y = 0.0;
            let ys = (0..rows.len())
                .map(|n| {
                    let (ends, starts) = gaps.get(n).copied().unwrap_or_default();
                    y += (ends + starts) as f32 * 5.0;
                    let at = y;
                    y += 20.0;
                    at
                })
                .collect();
            Self { rows, ys, gaps }
        }

        fn plain(n: usize) -> Self {
            Self::new(lines(n), Vec::new())
        }

        fn place(&self) -> Place<'_> {
            Place {
                rows: &self.rows,
                ys: &self.ys,
                gaps: &self.gaps,
                line_height: 20.0,
                clip: Rect::new(100.0, 0.0, 200.0, 300.0),
                origin: 108.0,
                cell: 8.0,
            }
        }
    }

    fn quads(blocks: &[CodeBlock], place: &Place<'_>) -> Vec<Quad> {
        let mut quads = Vec::new();
        tints(blocks, place, &COLORS, &mut quads);
        quads
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    fn area(quads: &[Quad]) -> f32 {
        quads.iter().map(|q| q.rect.width * q.rect.height).sum()
    }

    fn assert_disjoint(quads: &[Quad]) {
        for (n, a) in quads.iter().enumerate() {
            for b in &quads[n + 1..] {
                assert!(!overlap(a.rect, b.rect), "{a:?} {b:?}");
            }
        }
    }

    fn edge(left: f32, right: f32) -> Edge {
        Edge {
            left,
            right,
            cut: false,
        }
    }

    fn corners(quads: &[Quad]) -> Vec<(CornerAt, Rect, Rgba)> {
        quads
            .iter()
            .filter_map(|q| q.corner.map(|c| (c.at, q.rect, c.outside)))
            .collect()
    }

    /// The top and bottom of the area tinted `color`.
    fn extent(quads: &[Quad], color: Rgba) -> (f32, f32) {
        quads
            .iter()
            .filter(|q| q.color == color)
            .fold((f32::MAX, f32::MIN), |(top, bottom), q| {
                (top.min(q.rect.y), bottom.max(q.rect.y + q.rect.height))
            })
    }

    #[test]
    fn boxes_run_to_the_text_areas_edge_a_cell_in_per_depth() {
        let rows = Drawn::plain(6);
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4), block(2..=3, 3, 8)];
        let edges = rows.place().edges(&blocks);
        assert_eq!(
            edges,
            [edge(100.0, 292.0), edge(132.0, 284.0), edge(164.0, 276.0)]
        );
    }

    #[test]
    fn nested_boxes_fill_each_pixel_once_with_their_corners() {
        let rows = Drawn::plain(6);
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4), block(2..=3, 3, 8)];
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        assert!(
            (area(&quads) - 192.0 * 120.0).abs() < 0.01,
            "{}",
            area(&quads)
        );
        let corners = corners(&quads);
        assert_eq!(corners.len(), 2 + 4 + 4);
        assert!(corners.contains(&(
            CornerAt::TopLeft,
            Rect::new(132.0, 20.0, 4.0, 4.0),
            COLORS[0]
        )));
        assert!(corners.contains(&(
            CornerAt::BottomRight,
            Rect::new(272.0, 76.0, 4.0, 4.0),
            COLORS[1]
        )));
        let inner = quads.iter().filter(|q| q.color == COLORS[2]);
        let inner_area: f32 = inner.map(|q| q.rect.width * q.rect.height).sum();
        assert!((inner_area - 112.0 * 40.0).abs() < 0.01, "{inner_area}");
    }

    #[test]
    fn boxes_grow_into_their_gap_units_the_outer_one_further() {
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4), block(1..=3, 3, 8)];
        let rows = Drawn::new(
            lines(6),
            vec![(0, 0), (0, 2), (0, 0), (0, 0), (1, 0), (1, 0)],
        );
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        let (first, fourth, fifth) = (rows.ys[1], rows.ys[4], rows.ys[5]);
        assert_eq!(
            extent(&quads, COLORS[1]).0,
            first - 10.0,
            "outer starting box"
        );
        assert_eq!(extent(&quads, COLORS[2]), (first - 5.0, fourth));
        assert_eq!(extent(&quads, COLORS[1]).1, fifth);
        let tinted = area(&quads);
        let whole = 192.0 * (rows.ys[5] + 20.0);
        assert!((tinted - whole).abs() < 0.01, "{tinted} {whole}");
    }

    #[test]
    fn a_capped_gap_shows_the_outermost_blocks() {
        let blocks = [block(0..=3, 1, 0), block(1..=3, 2, 4), block(2..=3, 3, 8)];
        let rows = Drawn::new(lines(5), vec![(0, 0), (0, 0), (0, 0), (0, 0), (2, 0)]);
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        let third = rows.ys[3];
        assert_eq!(extent(&quads, COLORS[0]).1, third + 30.0);
        assert_eq!(extent(&quads, COLORS[1]).1, third + 25.0);
        assert_eq!(extent(&quads, COLORS[2]).1, third + 20.0);
    }

    #[test]
    fn an_else_block_takes_its_first_row_and_the_one_before_ends_above_it() {
        let blocks = [block(0..=6, 1, 0), block(1..=3, 2, 4), block(3..=5, 2, 4)];
        let rows = Drawn::new(
            lines(7),
            vec![(0, 0), (0, 1), (0, 0), (0, 1), (0, 0), (0, 0), (1, 0)],
        );
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        let third = rows.ys[3];
        let corners = corners(&quads);
        assert!(corners.contains(&(
            CornerAt::BottomLeft,
            Rect::new(132.0, third - 9.0, 4.0, 4.0),
            COLORS[0]
        )));
        assert!(corners.contains(&(
            CornerAt::TopLeft,
            Rect::new(132.0, third - 5.0, 4.0, 4.0),
            COLORS[0]
        )));
    }

    #[test]
    fn the_outermost_corners_open_onto_the_background() {
        let rows = Drawn::plain(3);
        let blocks = [block(0..=1, 1, 2)];
        let quads = quads(&blocks, &rows.place());
        let corners: Vec<(CornerAt, Rgba)> = corners(&quads)
            .into_iter()
            .map(|(at, _, outside)| (at, outside))
            .collect();
        assert_eq!(
            corners,
            [
                (CornerAt::TopLeft, Rgba::TRANSPARENT),
                (CornerAt::TopRight, Rgba::TRANSPARENT),
                (CornerAt::BottomLeft, Rgba::TRANSPARENT),
                (CornerAt::BottomRight, Rgba::TRANSPARENT),
            ]
        );
        assert_disjoint(&quads);
        assert!((area(&quads) - 176.0 * 40.0).abs() < 0.01);
    }

    #[test]
    fn plain_rows_with_the_same_spans_merge() {
        let rows = Drawn::plain(8);
        let blocks = [block(0..=7, 1, 0)];
        let quads = quads(&blocks, &rows.place());
        let plain: Vec<Rect> = quads
            .iter()
            .filter(|q| q.corner.is_none() && q.rect.height > 4.0)
            .map(|q| q.rect)
            .collect();
        assert!(
            plain.contains(&Rect::new(100.0, 20.0, 192.0, 140.0)),
            "{plain:?}"
        );
    }

    #[test]
    fn a_child_opening_on_its_parents_line_steps_half_a_cell() {
        let rows = Drawn::plain(3);
        let blocks = [block(0..=2, 1, 0), block(0..=1, 2, 0)];
        let edges = rows.place().edges(&blocks);
        assert_eq!(edges[1], edge(104.0, 284.0));
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        assert!((area(&quads) - 192.0 * 60.0).abs() < 0.01);
    }

    #[test]
    fn scrolled_sideways_a_cut_left_edge_stays_square() {
        let rows = Drawn::plain(2);
        let scrolled = Place {
            origin: 108.0 - 80.0,
            ..rows.place()
        };
        let blocks = [block(0..=0, 1, 4)];
        let edges = scrolled.edges(&blocks);
        assert_eq!(
            edges,
            [Edge {
                left: 100.0,
                right: 292.0,
                cut: true
            }]
        );
        let corners: Vec<CornerAt> = corners(&quads(&blocks, &scrolled))
            .into_iter()
            .map(|(at, _, _)| at)
            .collect();
        assert_eq!(corners, [CornerAt::TopRight, CornerAt::BottomRight]);
    }

    #[test]
    fn the_radius_is_clamped_by_the_line_height_and_the_cell() {
        let rows = Drawn::plain(1);
        let short = Place {
            line_height: 12.0,
            ..rows.place()
        };
        assert!((short.radius() - 3.0).abs() < f32::EPSILON);
        let narrow = Place {
            cell: 5.0,
            ..rows.place()
        };
        assert!((narrow.radius() - 2.5).abs() < f32::EPSILON);
        assert!((rows.place().radius() - CORNER).abs() < f32::EPSILON);
    }

    #[test]
    fn no_bottom_corners_on_the_last_drawn_row_or_top_ones_above_the_first_line() {
        let blocks = [block(0..=5, 1, 0)];
        let below = Drawn::new(lines(2)[1..].to_vec(), Vec::new());
        assert!(
            quads(&blocks, &below.place())
                .iter()
                .all(|q| q.corner.is_none())
        );
        let rows = Drawn::plain(2);
        let corners: Vec<CornerAt> = corners(&quads(&blocks, &rows.place()))
            .into_iter()
            .map(|(at, _, _)| at)
            .collect();
        assert_eq!(corners, [CornerAt::TopLeft, CornerAt::TopRight]);
    }

    #[test]
    fn colors_cycle_after_four_depths() {
        let rows = Drawn::plain(1);
        let blocks: Vec<CodeBlock> = (1..=5)
            .map(|depth| block(0..=1, depth, depth * 2))
            .collect();
        let (mut links, mut out) = (Vec::new(), Vec::new());
        let edges = rows.place().edges(&blocks);
        let all: Vec<usize> = (0..blocks.len()).collect();
        chain(&blocks, &edges, &all, &mut links);
        spans(&blocks, &COLORS, &links, &mut out);
        let middle = out.iter().map(|s| s.2).nth(4);
        assert_eq!(middle, Some(COLORS[0]));
    }

    #[test]
    fn virtual_rows_above_the_first_line_stay_out() {
        let rows = Drawn::plain(0);
        let rows = Drawn::new(
            vec![
                ViewRow::Virtual { line: 1, index: 0 },
                ViewRow::Line { line: 1, part: 0 },
                ViewRow::Virtual { line: 2, index: 0 },
                ViewRow::Line { line: 2, part: 0 },
                ViewRow::Line { line: 3, part: 0 },
            ],
            rows.gaps,
        );
        let blocks = [block(1..=2, 1, 0)];
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        assert!(quads.iter().all(|q| q.rect.y >= 20.0 && q.rect.y < 80.0));
        assert!((area(&quads) - 192.0 * 60.0).abs() < 0.01);
    }

    #[test]
    fn the_rule_dashes_each_row_of_the_cursors_block() {
        let rows = Drawn::new(lines(6), vec![(0, 0), (0, 1)]);
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4)];
        let rule = rule(&blocks, &blocks[1], &rows.place());
        let expect: Vec<Rect> = rows.ys[1..=4]
            .iter()
            .map(|&y| Rect::new(133.0, y + 5.0, 2.0, 10.0))
            .collect();
        assert_eq!(rule, expect);
        let gone = block(9..=12, 1, 0);
        assert_eq!(super::rule(&blocks, &gone, &rows.place()), []);
    }
}
