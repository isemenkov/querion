//! Code blocks drawn as boxes under the text, as wide as the text area
//! less their padding, with rounded corners and room in the gaps above
//! their first row and below their last. The drawn area is cut into
//! slices, each row and each gap unit, and each slice into disjoint
//! spans, one color each, so a pixel is filled once whatever the depth;
//! slices with the same spans that no corner crosses merge into one quad
//! per span. A corner's square may cross several slices; each slice cuts
//! out its piece, which names the whole square so the arc runs on.

use querion_editor::{CodeBlock, ROW_UNITS, ViewRow};
use querion_render::{Corner, CornerAt, Quad, Rect, Rgba};

use crate::component::{clipped, push_clipped};

/// The radius of a box's corners in logical pixels, before
/// [`Place::radius`] clamps it.
pub(crate) const CORNER: f32 = 8.0;

/// The width of the rule beside the cursor's block.
const RULE_WIDTH: f32 = 2.0;

/// Where a view's rows are drawn.
pub(crate) struct Place<'a> {
    /// The drawn rows.
    pub(crate) rows: &'a [ViewRow],
    /// Each drawn row's top.
    pub(crate) ys: &'a [f32],
    /// The gap units above each drawn row: of blocks ending, of the
    /// separator between siblings, of blocks starting.
    pub(crate) gaps: &'a [(usize, usize, usize)],
    pub(crate) line_height: f32,
    /// The text area.
    pub(crate) clip: Rect,
    /// The x of the text's column zero, scrolled.
    pub(crate) origin: f32,
    pub(crate) cell: f32,
    /// Whether the last drawn row is the view's last.
    pub(crate) end: bool,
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

    /// The corner radius: [`CORNER`], at most half a line, as a box is
    /// at least a row high, and at most what keeps a box's corner inside
    /// the arc of the box around it: a box lies at least `step` (half a
    /// cell, one gap unit) in from its parent on both axes, and its
    /// corner lies inside the parent's arc while `step` is at least
    /// `radius (1 - 1/√2)`.
    #[allow(clippy::cast_precision_loss)]
    fn radius(&self) -> f32 {
        let step = (self.cell / 2.0).min(self.line_height / ROW_UNITS as f32);
        CORNER
            .min(self.line_height / 2.0)
            .min(step / (1.0 - std::f32::consts::FRAC_1_SQRT_2))
    }

    /// The slices of the drawn rows, top down: each row's gap units,
    /// then the row.
    #[allow(clippy::cast_precision_loss)]
    fn slices(&self) -> Vec<Slice> {
        let unit = self.line_height / ROW_UNITS as f32;
        let mut out = Vec::with_capacity(self.rows.len());
        for (n, &y) in self.ys.iter().enumerate().take(self.rows.len()) {
            let (ends, between, starts) = self.gaps.get(n).copied().unwrap_or_default();
            let total = ends + between + starts;
            for k in 0..total {
                let at = if k < ends {
                    Unit::End(k)
                } else if k < ends + between {
                    Unit::Between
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
/// top, the separator between siblings, or the `n`th of the blocks
/// starting on the row, from the row up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    End(usize),
    Between,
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

/// The last line each of `blocks` is drawn on: the one above its last
/// when a block no deeper starts there (`} else {`), as that row is the
/// later block's.
fn drawn_ends(blocks: &[CodeBlock]) -> Vec<usize> {
    blocks
        .iter()
        .map(|block| {
            let end = *block.lines.end();
            let shared = *block.lines.start() < end
                && blocks
                    .iter()
                    .any(|other| *other.lines.start() == end && other.depth <= block.depth);
            if shared { end - 1 } else { end }
        })
        .collect()
}

/// Whether `row` lies in `block`, drawn down to line `last`: its lines'
/// text, and the virtual rows above every line but the first.
fn covers(block: &CodeBlock, last: usize, row: ViewRow) -> bool {
    match row {
        ViewRow::Line { line, .. } => *block.lines.start() <= line && line <= last,
        ViewRow::Virtual { line, .. } => *block.lines.start() < line && line <= last,
    }
}

/// Whether `row` is the first row of `block`'s first line.
fn starts(block: &CodeBlock, row: ViewRow) -> bool {
    row == ViewRow::Line {
        line: *block.lines.start(),
        part: 0,
    }
}

/// The blocks each slice shows, by index into `blocks`, each drawn down
/// to its line in `last`. A row shows the blocks covering it; a gap
/// unit the blocks covering the rows on both sides, and of the blocks
/// ending above it or starting below it, the outermost as many as the
/// units of their kind reach it; the separator shows no more. A block
/// whose last line is a deeper one's first does not end there, that
/// block is drawn on its last row.
fn shown(
    blocks: &[CodeBlock],
    last: &[usize],
    place: &Place<'_>,
    slice: &Slice,
    out: &mut Vec<usize>,
) {
    out.clear();
    let row = place.rows[slice.row];
    let Some((unit, ends, starts_n)) = slice.unit else {
        out.extend((0..blocks.len()).filter(|&n| covers(&blocks[n], last[n], row)));
        return;
    };
    let Some(&above) = slice.row.checked_sub(1).and_then(|n| place.rows.get(n)) else {
        return;
    };
    let mut ending: Vec<usize> = Vec::new();
    let mut starting: Vec<usize> = Vec::new();
    for (n, block) in blocks.iter().enumerate() {
        let (up, down) = (covers(block, last[n], above), covers(block, last[n], row));
        if up && down {
            out.push(n);
        } else if up
            && !blocks
                .iter()
                .any(|other| other.lines.start() == block.lines.end() && other.depth > block.depth)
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
        Unit::Between => {}
        Unit::Start(d) => {
            by_depth(&mut starting);
            out.extend(starting.iter().take(starts_n.saturating_sub(d)));
        }
    }
    out.sort_unstable();
}

/// A part of a slice one block colors.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    from: f32,
    to: f32,
    color: Rgba,
    block: usize,
}

/// Whether two slices' spans draw the same.
fn same_look(a: &[Span], b: &[Span]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| (a.from, a.to, a.color) == (b.from, b.to, b.color))
}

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
    let n = colors.len();
    let i = (blocks[at].depth.max(1) - 1) % (2 * n - 2);
    colors[if i < n { i } else { 2 * n - 2 - i }]
}

/// The disjoint spans of a chain: each block's color from its left edge
/// to the next one's and from the next one's right edge to its own.
fn spans(blocks: &[CodeBlock], colors: &[Rgba; 4], chain: &Chain, out: &mut Vec<Span>) {
    out.clear();
    let span = |from, to, block| Span {
        from,
        to,
        color: color_of(blocks, colors, block),
        block,
    };
    for pair in chain.windows(2) {
        let ((outer, left, _), (_, inner_left, _)) = (pair[0], pair[1]);
        if inner_left > left {
            out.push(span(left, inner_left, outer));
        }
    }
    if let Some(&(inner, left, right)) = chain.last() {
        out.push(span(left, right, inner));
    }
    for pair in chain.windows(2).rev() {
        let ((outer, _, right), (_, _, inner_right)) = (pair[0], pair[1]);
        if right > inner_right {
            out.push(span(inner_right, right, outer));
        }
    }
}

/// How far apart two edges may be and still count as one.
const EPSILON: f32 = 0.01;

/// A box's rounded corner: which, its square a radius wide and high at
/// that corner of the box, and the color beyond its arc.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Square {
    block: usize,
    at: CornerAt,
    rect: Rect,
    outside: Rgba,
}

impl Square {
    fn crosses(&self, y: f32, bottom: f32) -> bool {
        self.rect.y < bottom - EPSILON && self.rect.y + self.rect.height > y + EPSILON
    }
}

/// The corner squares of each run of slices a block is drawn in: top
/// ones where the run starts below the first slice or the block starts
/// on the first row, bottom ones where it ends above the last slice or
/// the drawn rows end with the document. None on a left edge the text
/// area cuts, on a box narrower than two radii or on a run lower than
/// two radii.
fn squares(
    blocks: &[CodeBlock],
    edges: &[Edge],
    colors: &[Rgba; 4],
    place: &Place<'_>,
    (slices, chains): (&[Slice], &[Chain]),
    radius: f32,
) -> Vec<Square> {
    let mut out = Vec::new();
    let find = |chain: &Chain, block: usize| chain.iter().position(|&(at, _, _)| at == block);
    let mut corners = |chain: &Chain, k: usize, y: f32, (left_at, right_at)| {
        let (block, left, right) = chain[k];
        if right - left < 2.0 * radius - EPSILON {
            return;
        }
        let outside = k.checked_sub(1).map_or(Rgba::TRANSPARENT, |outer| {
            color_of(blocks, colors, chain[outer].0)
        });
        let square = |x, at| Square {
            block,
            at,
            rect: Rect::new(x, y, radius, radius),
            outside,
        };
        if !edges[block].cut {
            out.push(square(left, left_at));
        }
        out.push(square(right - radius, right_at));
    };
    for (block, code) in blocks.iter().enumerate() {
        let mut n = 0;
        while n < slices.len() {
            let Some(first) = find(&chains[n], block) else {
                n += 1;
                continue;
            };
            let mut end = n;
            while end + 1 < slices.len() && find(&chains[end + 1], block).is_some() {
                end += 1;
            }
            let top = slices[n].y;
            let bottom = slices[end].y + slices[end].height;
            if bottom - top >= 2.0 * radius - EPSILON {
                if n > 0 || starts(code, place.rows[0]) {
                    corners(
                        &chains[n],
                        first,
                        top,
                        (CornerAt::TopLeft, CornerAt::TopRight),
                    );
                }
                if end + 1 < slices.len() || place.end {
                    let last = find(&chains[end], block).unwrap_or(first);
                    corners(
                        &chains[end],
                        last,
                        bottom - radius,
                        (CornerAt::BottomLeft, CornerAt::BottomRight),
                    );
                }
            }
            n = end + 1;
        }
    }
    out
}

/// The spans over `y..bottom`, each cut by the squares of its own block
/// in `squares` into corner pieces that name their whole square and
/// plain rects, all cut to `clip`.
fn band(
    spans: &[Span],
    squares: &[Square],
    (y, bottom): (f32, f32),
    clip: Rect,
    quads: &mut Vec<Quad>,
) {
    let mut pieces: Vec<&Square> = Vec::new();
    for span in spans {
        pieces.clear();
        pieces.extend(squares.iter().filter(|square| {
            square.block == span.block
                && square.rect.x < span.to - EPSILON
                && square.rect.x + square.rect.width > span.from + EPSILON
        }));
        pieces.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
        let mut from = span.from;
        for square in &pieces {
            let left = square.rect.x.max(from);
            let right = (square.rect.x + square.rect.width).min(span.to);
            push_clipped(
                quads,
                Rect::new(from, y, left - from, bottom - y),
                span.color,
                clip,
            );
            if let Some(rect) = clipped(Rect::new(left, y, right - left, bottom - y), clip) {
                quads.push(Quad {
                    corner: Some(Corner {
                        at: square.at,
                        square: square.rect,
                        outside: square.outside,
                    }),
                    ..Quad::new(rect, span.color)
                });
            }
            from = right;
        }
        push_clipped(
            quads,
            Rect::new(from, y, span.to - from, bottom - y),
            span.color,
            clip,
        );
    }
}

/// A slice some squares cross, cut into bands at the squares' tops and
/// bottoms.
fn rounded(
    spans: &[Span],
    squares: &[Square],
    (y, bottom): (f32, f32),
    clip: Rect,
    quads: &mut Vec<Quad>,
) {
    let mut cuts = vec![y, bottom];
    for square in squares {
        for at in [square.rect.y, square.rect.y + square.rect.height] {
            if at > y + EPSILON && at < bottom - EPSILON {
                cuts.push(at);
            }
        }
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < EPSILON);
    let mut active = Vec::new();
    for pair in cuts.windows(2) {
        active.clear();
        active.extend(
            squares
                .iter()
                .filter(|square| square.crosses(pair[0], pair[1])),
        );
        band(spans, &active, (pair[0], pair[1]), clip, quads);
    }
}

/// The blocks' tints over the drawn rows and the gaps between them,
/// slices with the same spans that no corner crosses in one quad per
/// span.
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
    let last = drawn_ends(blocks);
    let mut drawn = Vec::new();
    let chains: Vec<Chain> = slices
        .iter()
        .map(|slice| {
            shown(blocks, &last, place, slice, &mut drawn);
            let mut out = Vec::new();
            chain(blocks, &edges, &drawn, &mut out);
            out
        })
        .collect();
    let squares = squares(blocks, &edges, colors, place, (&slices, &chains), radius);
    let flush = |from: usize, to: usize, spans: &[Span], quads: &mut Vec<Quad>| {
        let y = slices[from].y;
        let bottom = slices[to - 1].y + slices[to - 1].height;
        band(spans, &[], (y, bottom), place.clip, quads);
    };
    let mut run: Option<(usize, Vec<Span>)> = None;
    let (mut slice_spans, mut crossing) = (Vec::new(), Vec::new());
    for (n, slice) in slices.iter().enumerate() {
        let bottom = slice.y + slice.height;
        spans(blocks, colors, &chains[n], &mut slice_spans);
        crossing.clear();
        crossing.extend(
            squares
                .iter()
                .filter(|square| square.crosses(slice.y, bottom)),
        );
        if crossing.is_empty()
            && run
                .as_ref()
                .is_some_and(|(_, spans)| same_look(spans, &slice_spans))
        {
            continue;
        }
        if let Some((from, spans)) = run.take() {
            flush(from, n, &spans, quads);
        }
        if crossing.is_empty() {
            run = Some((n, slice_spans.clone()));
        } else {
            rounded(
                &slice_spans,
                &crossing,
                (slice.y, bottom),
                place.clip,
                quads,
            );
        }
    }
    if let Some((from, spans)) = run {
        flush(from, slices.len(), &spans, quads);
    }
}

/// A dashed rule [`RULE_WIDTH`] wide ending one pixel left of the left
/// edge of `cursor`, one of `blocks`, so it never covers text: in the
/// box around it, or left of the text area where the box's edge is the
/// text area's. On each of its drawn rows one dash three
/// quarters of a line high, an eighth of a line down, so the dashes
/// stay put as the view scrolls.
pub(crate) fn rule(blocks: &[CodeBlock], cursor: &CodeBlock, place: &Place<'_>) -> Vec<Rect> {
    let Some(at) = blocks.iter().position(|block| block.lines == cursor.lines) else {
        return Vec::new();
    };
    let left = place.edges(blocks)[at].left - 1.0 - RULE_WIDTH;
    let last = drawn_ends(blocks)[at];
    place
        .rows
        .iter()
        .zip(place.ys)
        .filter(|&(&row, _)| covers(cursor, last, row))
        .map(|(_, &y)| {
            Rect::new(
                left,
                y + place.line_height / 8.0,
                RULE_WIDTH,
                place.line_height * 0.75,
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
        gaps: Vec<(usize, usize, usize)>,
    }

    impl Drawn {
        #[allow(clippy::cast_precision_loss)]
        fn new(rows: Vec<ViewRow>, gaps: Vec<(usize, usize, usize)>) -> Self {
            let mut y = 0.0;
            let ys = (0..rows.len())
                .map(|n| {
                    let (ends, between, starts) = gaps.get(n).copied().unwrap_or_default();
                    y += (ends + between + starts) as f32 * 5.0;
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
                end: false,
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

    /// Each corner's square once, in the order its first piece comes.
    fn corners(quads: &[Quad]) -> Vec<(CornerAt, Rect, Rgba)> {
        let mut out: Vec<(CornerAt, Rect, Rgba)> = Vec::new();
        for corner in quads.iter().filter_map(|q| q.corner) {
            let corner = (corner.at, corner.square, corner.outside);
            if !out.contains(&corner) {
                out.push(corner);
            }
        }
        out
    }

    /// The pieces naming `square`.
    fn pieces(quads: &[Quad], square: Rect) -> Vec<Rect> {
        quads
            .iter()
            .filter(|q| q.corner.is_some_and(|c| c.square == square))
            .map(|q| q.rect)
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
            Rect::new(132.0, 20.0, 8.0, 8.0),
            COLORS[0]
        )));
        assert!(corners.contains(&(
            CornerAt::BottomRight,
            Rect::new(268.0, 72.0, 8.0, 8.0),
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
            vec![
                (0, 0, 0),
                (0, 0, 2),
                (0, 0, 0),
                (0, 0, 0),
                (1, 0, 0),
                (1, 0, 0),
            ],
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
        let rows = Drawn::new(
            lines(5),
            vec![(0, 0, 0), (0, 0, 0), (0, 0, 0), (0, 0, 0), (2, 0, 0)],
        );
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
            vec![
                (0, 0, 0),
                (0, 0, 1),
                (0, 0, 0),
                (1, 1, 1),
                (0, 0, 0),
                (0, 0, 0),
                (1, 0, 0),
            ],
        );
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        let whole = 192.0 * (rows.ys[6] + 20.0);
        assert!((area(&quads) - whole).abs() < 0.01, "{}", area(&quads));
        let third = rows.ys[3];
        let between = |q: &&Quad| q.rect.y >= third - 10.0 && q.rect.y < third - 5.0;
        assert!(
            quads.iter().filter(between).all(|q| q.color == COLORS[0]),
            "{quads:?}"
        );
        let corners = corners(&quads);
        assert!(corners.contains(&(
            CornerAt::BottomLeft,
            Rect::new(132.0, third - 18.0, 8.0, 8.0),
            COLORS[0]
        )));
        assert!(corners.contains(&(
            CornerAt::TopLeft,
            Rect::new(132.0, third - 5.0, 8.0, 8.0),
            COLORS[0]
        )));
        let ifs = rule(&blocks, &blocks[1], &rows.place());
        assert_eq!(
            ifs.iter().map(|r| r.y).collect::<Vec<_>>(),
            [rows.ys[1] + 2.5, rows.ys[2] + 2.5],
            "the shared row is the else block's"
        );
    }

    #[test]
    fn top_level_siblings_part_on_the_background() {
        let blocks = [block(0..=1, 1, 0), block(2..=3, 1, 0)];
        let rows = Drawn::new(lines(4), vec![(0, 0, 0), (0, 0, 0), (1, 1, 1)]);
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        assert!(
            quads
                .iter()
                .all(|q| !overlap(q.rect, Rect::new(100.0, 45.0, 200.0, 5.0))),
            "{quads:?}"
        );
        assert!(
            (area(&quads) - 192.0 * 90.0).abs() < 0.01,
            "{}",
            area(&quads)
        );
        let corners = corners(&quads);
        assert_eq!(corners.len(), 6);
        assert!(corners.contains(&(
            CornerAt::BottomRight,
            Rect::new(284.0, 37.0, 8.0, 8.0),
            Rgba::TRANSPARENT
        )));
        assert!(corners.contains(&(
            CornerAt::TopLeft,
            Rect::new(100.0, 50.0, 8.0, 8.0),
            Rgba::TRANSPARENT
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
            .filter(|q| q.corner.is_none())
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
        assert!((rows.place().radius() - 8.0).abs() < f32::EPSILON);
        let short = Place {
            line_height: 12.0,
            ..rows.place()
        };
        assert!((short.radius() - 6.0).abs() < 0.001, "{}", short.radius());
        let narrow = Place {
            cell: 4.0,
            ..rows.place()
        };
        let most = 2.0 / (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        assert!(
            (narrow.radius() - most).abs() < 0.001,
            "{}",
            narrow.radius()
        );
    }

    #[test]
    fn a_corner_crossing_slices_is_cut_into_pieces_naming_its_square() {
        let blocks = [block(1..=2, 1, 0)];
        let units = Drawn::new(lines(3), vec![(0, 0, 0), (0, 0, 2), (0, 0, 0)]);
        let quads = quads(&blocks, &units.place());
        assert_disjoint(&quads);
        let square = Rect::new(100.0, 20.0, 8.0, 8.0);
        assert!(corners(&quads).contains(&(CornerAt::TopLeft, square, Rgba::TRANSPARENT)));
        assert_eq!(
            pieces(&quads, square),
            [
                Rect::new(100.0, 20.0, 8.0, 5.0),
                Rect::new(100.0, 25.0, 8.0, 3.0)
            ]
        );
        let unit = Drawn::new(lines(3), vec![(0, 0, 0), (0, 0, 1), (0, 0, 0)]);
        let quads = super::tests::quads(&blocks, &unit.place());
        assert_disjoint(&quads);
        assert!(
            (area(&quads) - 192.0 * 45.0).abs() < 0.01,
            "{}",
            area(&quads)
        );
        assert_eq!(
            pieces(&quads, Rect::new(284.0, 20.0, 8.0, 8.0)),
            [
                Rect::new(284.0, 20.0, 8.0, 5.0),
                Rect::new(284.0, 25.0, 8.0, 3.0)
            ]
        );
    }

    #[test]
    fn a_parents_corner_piece_stops_at_its_childs_edge() {
        let blocks = [block(1..=3, 1, 0), block(1..=2, 2, 0)];
        let rows = Drawn::new(lines(4), vec![(0, 0, 0), (0, 0, 2), (0, 0, 0), (1, 0, 0)]);
        let quads = quads(&blocks, &rows.place());
        assert_disjoint(&quads);
        let parent = Rect::new(100.0, 20.0, 8.0, 8.0);
        assert_eq!(
            pieces(&quads, parent),
            [
                Rect::new(100.0, 20.0, 8.0, 5.0),
                Rect::new(100.0, 25.0, 4.0, 3.0)
            ]
        );
        assert!(
            quads
                .iter()
                .filter(|q| q.color == COLORS[0] && q.rect.y >= 25.0 && q.rect.y < 28.0)
                .all(|q| q.rect.x + q.rect.width <= 104.0 || q.rect.x >= 276.0),
            "{quads:?}"
        );
        let whole = 192.0 * (rows.ys[3] + 20.0 - 20.0);
        assert!(
            (area(&quads) - whole).abs() < 0.01,
            "{} {whole}",
            area(&quads)
        );
    }

    #[test]
    fn a_corner_half_above_the_text_area_is_clipped() {
        let rows = Drawn::plain(3);
        let place = Place {
            clip: Rect::new(100.0, 4.0, 200.0, 300.0),
            ..rows.place()
        };
        let quads = quads(&[block(0..=1, 1, 2)], &place);
        let square = Rect::new(116.0, 0.0, 8.0, 8.0);
        assert_eq!(pieces(&quads, square), [Rect::new(116.0, 4.0, 8.0, 4.0)]);
        assert!(
            (area(&quads) - 176.0 * 36.0).abs() < 0.01,
            "{}",
            area(&quads)
        );
    }

    #[test]
    fn a_box_narrower_than_two_radii_stays_square() {
        let rows = Drawn::plain(3);
        let quads = quads(&[block(0..=1, 1, 23)], &rows.place());
        assert_eq!(quads.len(), 1);
        assert_eq!(
            quads[0],
            Quad::new(Rect::new(284.0, 0.0, 8.0, 40.0), COLORS[0])
        );
    }

    #[test]
    fn bottom_corners_on_the_last_drawn_row_only_at_the_documents_end() {
        let blocks = [block(0..=5, 1, 0)];
        let below = Drawn::new(lines(2)[1..].to_vec(), Vec::new());
        assert!(
            quads(&blocks, &below.place())
                .iter()
                .all(|q| q.corner.is_none())
        );
        let rows = Drawn::plain(2);
        let at = |place: &Place<'_>| -> Vec<CornerAt> {
            corners(&quads(&blocks, place))
                .into_iter()
                .map(|(at, _, _)| at)
                .collect()
        };
        assert_eq!(at(&rows.place()), [CornerAt::TopLeft, CornerAt::TopRight]);
        let end = Place {
            end: true,
            ..rows.place()
        };
        assert_eq!(
            at(&end),
            [
                CornerAt::TopLeft,
                CornerAt::TopRight,
                CornerAt::BottomLeft,
                CornerAt::BottomRight
            ]
        );
        let quads = quads(&blocks, &end);
        assert_disjoint(&quads);
        assert!((area(&quads) - 192.0 * 40.0).abs() < 0.01);
    }

    #[test]
    fn colors_bounce_back_after_four_depths() {
        let blocks: Vec<CodeBlock> = (1..=10)
            .map(|depth| block(0..=1, depth, depth * 2))
            .collect();
        let by_depth: Vec<Rgba> = (0..blocks.len())
            .map(|at| color_of(&blocks, &COLORS, at))
            .collect();
        let tints = [0, 1, 2, 3, 2, 1, 0, 1, 2, 3].map(|i| COLORS[i]);
        assert_eq!(by_depth, tints);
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
        let rows = Drawn::new(lines(6), vec![(0, 0, 0), (0, 0, 1)]);
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4)];
        let rule = rule(&blocks, &blocks[1], &rows.place());
        let expect: Vec<Rect> = rows.ys[1..=4]
            .iter()
            .map(|&y| Rect::new(129.0, y + 2.5, 2.0, 15.0))
            .collect();
        assert_eq!(rule, expect);
        let top: Vec<Rect> = rows.ys[..6]
            .iter()
            .map(|&y| Rect::new(97.0, y + 2.5, 2.0, 15.0))
            .collect();
        assert_eq!(super::rule(&blocks, &blocks[0], &rows.place()), top);
        let gone = block(9..=12, 1, 0);
        assert_eq!(super::rule(&blocks, &gone, &rows.place()), []);
    }
}
