//! Code blocks drawn as boxes under the text: each row cut into
//! disjoint spans, one color each, so a pixel is filled once whatever
//! the depth, and rows with the same spans merged into one quad per
//! span.

use glyph_editor::{CodeBlock, ViewRow};
use glyph_render::{Quad, Rect, Rgba};

use crate::component::push_clipped;

/// The fewest cells a box spans from the text's column zero, rustfmt's
/// width, so the edge stays put while scrolling through ordinary code.
const MIN_COLUMNS: f32 = 100.0;

/// The cells between the widest drawn row and the outermost box's edge.
const PAD_COLUMNS: f32 = 2.0;

/// The right edge every box of a view shares before its depth padding:
/// two cells past the widest drawn row, at least as far as 100 cells
/// from the text's column zero, and never past the text area. Boxes
/// end there rather than at the text area's edge, as each pixel they
/// cover costs fill.
pub(crate) fn right_edge(origin: f32, widest: f32, cell: f32, clip: Rect) -> f32 {
    (origin + widest.max(MIN_COLUMNS * cell) + PAD_COLUMNS * cell).min(clip.x + clip.width)
}

/// Where a view's rows are drawn.
pub(crate) struct Place<'a> {
    /// The drawn rows, the first at `top`.
    pub(crate) rows: &'a [ViewRow],
    pub(crate) top: f32,
    pub(crate) line_height: f32,
    /// The text area.
    pub(crate) clip: Rect,
    /// The x of the text's column zero, scrolled.
    pub(crate) origin: f32,
    pub(crate) cell: f32,
    /// The right edge of the outermost boxes, from [`right_edge`].
    pub(crate) right: f32,
}

impl Place<'_> {
    /// Each block's left and right edge, in the order of `blocks`: the
    /// left half a cell before its indent, at least a quarter cell right
    /// of the block around it and never left of the text area; the right
    /// at the shared edge, half a cell further in per depth.
    #[allow(clippy::cast_precision_loss)]
    fn edges(&self, blocks: &[CodeBlock]) -> Vec<(f32, f32)> {
        let mut edges: Vec<(f32, f32)> = Vec::with_capacity(blocks.len());
        let mut open: Vec<usize> = Vec::new();
        for (n, block) in blocks.iter().enumerate() {
            while open.last().is_some_and(|&outer| {
                let outer = &blocks[outer].lines;
                outer.start() > block.lines.start() || outer.end() < block.lines.end()
            }) {
                open.pop();
            }
            let mut left =
                (self.origin + block.indent as f32 * self.cell - self.cell / 2.0).max(self.clip.x);
            if let Some(&outer) = open.last() {
                left = left.max(edges[outer].0 + self.cell / 4.0);
            }
            let right = self.right - block.depth.saturating_sub(1) as f32 * self.cell / 2.0;
            edges.push((left, right));
            open.push(n);
        }
        edges
    }

    #[allow(clippy::cast_precision_loss)]
    fn y(&self, n: usize) -> f32 {
        self.top + n as f32 * self.line_height
    }
}

/// Whether `row` lies in `block`: its lines' text, and the virtual rows
/// above every line but the first.
fn covers(block: &CodeBlock, row: ViewRow) -> bool {
    match row {
        ViewRow::Line { line, .. } => block.lines.contains(&line),
        ViewRow::Virtual { line, .. } => *block.lines.start() < line && line <= *block.lines.end(),
    }
}

/// A row's spans: x from, x to and color.
type Spans = Vec<(f32, f32, Rgba)>;

/// The disjoint spans of one row from the blocks covering it, outermost
/// first: each block's color from its left edge to the next one's and
/// from the next one's right edge to its own. Of two blocks of one depth
/// meeting on the row, the later one counts.
fn row_spans(
    blocks: &[CodeBlock],
    edges: &[(f32, f32)],
    colors: &[Rgba; 4],
    row: ViewRow,
    out: &mut Spans,
) {
    out.clear();
    let mut chain: Vec<(usize, f32, f32)> = Vec::new();
    for (n, block) in blocks.iter().enumerate() {
        if !covers(block, row) {
            continue;
        }
        while chain
            .last()
            .is_some_and(|&(at, _, _)| blocks[at].depth >= block.depth)
        {
            chain.pop();
        }
        let (mut left, mut right) = edges[n];
        if let Some(&(_, outer_left, outer_right)) = chain.last() {
            left = left.max(outer_left);
            right = right.min(outer_right);
        }
        if left >= right {
            continue;
        }
        chain.push((n, left, right));
    }
    let color = |at: usize| colors[(blocks[at].depth.max(1) - 1) % colors.len()];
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

/// The blocks' tints over the drawn rows, rows with the same spans in
/// one quad per span.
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
    let mut run: (usize, Spans) = (0, Vec::new());
    let mut spans = Vec::new();
    let flush = |from: usize, to: usize, spans: &Spans, quads: &mut Vec<Quad>| {
        let (y, height) = (place.y(from), place.y(to) - place.y(from));
        for &(x1, x2, color) in spans {
            push_clipped(quads, Rect::new(x1, y, x2 - x1, height), color, place.clip);
        }
    };
    for (n, &row) in place.rows.iter().enumerate() {
        row_spans(blocks, &edges, colors, row, &mut spans);
        if n == 0 {
            std::mem::swap(&mut run.1, &mut spans);
            continue;
        }
        if spans != run.1 {
            flush(run.0, n, &run.1, quads);
            run.0 = n;
            std::mem::swap(&mut run.1, &mut spans);
        }
    }
    flush(run.0, place.rows.len(), &run.1, quads);
}

/// A rule one pixel wide down the left edge of `cursor`, one of
/// `blocks`, over its drawn rows.
pub(crate) fn rule(blocks: &[CodeBlock], cursor: &CodeBlock, place: &Place<'_>) -> Option<Rect> {
    let at = blocks
        .iter()
        .position(|block| block.lines == cursor.lines)?;
    let (left, _) = *place.edges(blocks).get(at)?;
    let first = place.rows.iter().position(|&row| covers(cursor, row))?;
    let last = place.rows.iter().rposition(|&row| covers(cursor, row))?;
    Some(Rect::new(
        left,
        place.y(first),
        1.0,
        place.y(last + 1) - place.y(first),
    ))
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

    fn place(rows: &[ViewRow]) -> Place<'_> {
        Place {
            rows,
            top: 0.0,
            line_height: 10.0,
            clip: Rect::new(100.0, 0.0, 200.0, 100.0),
            origin: 100.0,
            cell: 8.0,
            right: 300.0,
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

    #[test]
    fn nested_boxes_fill_each_pixel_once_with_rows_merged() {
        let rows = lines(6);
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4), block(2..=3, 3, 8)];
        let quads = quads(&blocks, &place(&rows));
        for (n, a) in quads.iter().enumerate() {
            for b in &quads[n + 1..] {
                assert!(!overlap(a.rect, b.rect), "{a:?} {b:?}");
            }
        }
        let area: f32 = quads.iter().map(|q| q.rect.width * q.rect.height).sum();
        assert!((area - 200.0 * 60.0).abs() < 0.01, "{area}");
        assert_eq!(quads.len(), 1 + 3 + 5 + 3 + 1);
        let full = quads.iter().find(|q| q.rect.y == 0.0).map(|q| q.rect);
        assert_eq!(full, Some(Rect::new(100.0, 0.0, 200.0, 10.0)));
        let inner: Vec<Rect> = quads
            .iter()
            .filter(|q| q.color == COLORS[2])
            .map(|q| q.rect)
            .collect();
        assert_eq!(inner, [Rect::new(160.0, 20.0, 132.0, 20.0)]);
    }

    #[test]
    fn a_child_opening_on_its_parents_line_steps_a_quarter_cell() {
        let rows = lines(3);
        let blocks = [block(0..=2, 1, 0), block(0..=1, 2, 0)];
        let edges = place(&rows).edges(&blocks);
        assert_eq!(edges, [(100.0, 300.0), (102.0, 296.0)]);
    }

    #[test]
    fn spans_are_cut_to_the_text_area_and_follow_the_scroll() {
        let rows = lines(2);
        let scrolled = Place {
            origin: 100.0 - 80.0,
            ..place(&rows)
        };
        let blocks = [block(0..=1, 1, 4), block(0..=1, 2, 16)];
        let edges = scrolled.edges(&blocks);
        assert_eq!(edges, [(100.0, 300.0), (144.0, 296.0)]);
        for quad in quads(&blocks, &scrolled) {
            assert!(quad.rect.x >= 100.0 && quad.rect.x + quad.rect.width <= 300.0);
        }
    }

    #[test]
    fn short_rows_end_the_boxes_two_cells_past_a_hundred() {
        let clip = Rect::new(100.0, 0.0, 2000.0, 100.0);
        assert_eq!(right_edge(100.0, 40.0, 8.0, clip), 100.0 + 800.0 + 16.0);
    }

    #[test]
    fn a_wider_row_moves_the_edge_two_cells_past_it() {
        let clip = Rect::new(100.0, 0.0, 2000.0, 100.0);
        assert_eq!(right_edge(100.0, 1000.0, 8.0, clip), 100.0 + 1000.0 + 16.0);
    }

    #[test]
    fn the_edge_stops_at_the_text_area() {
        let clip = Rect::new(100.0, 0.0, 500.0, 100.0);
        assert_eq!(right_edge(100.0, 40.0, 8.0, clip), 600.0);
        assert_eq!(right_edge(100.0, 3000.0, 8.0, clip), 600.0);
    }

    #[test]
    fn scrolled_sideways_the_edge_follows_the_origin() {
        let clip = Rect::new(100.0, 0.0, 2000.0, 100.0);
        assert_eq!(
            right_edge(100.0 - 80.0, 40.0, 8.0, clip),
            20.0 + 800.0 + 16.0
        );
    }

    #[test]
    fn boxes_end_at_the_shared_edge_stepping_in_by_depth() {
        let rows = lines(4);
        let narrow = Place {
            right: 250.0,
            ..place(&rows)
        };
        let blocks = [block(0..=3, 1, 0), block(1..=2, 2, 4), block(1..=2, 3, 8)];
        let edges = narrow.edges(&blocks);
        let rights: Vec<f32> = edges.iter().map(|e| e.1).collect();
        assert_eq!(rights, [250.0, 246.0, 242.0]);
        let quads = quads(&blocks, &narrow);
        for (n, a) in quads.iter().enumerate() {
            assert!(a.rect.x + a.rect.width <= 250.0, "{a:?}");
            for b in &quads[n + 1..] {
                assert!(!overlap(a.rect, b.rect), "{a:?} {b:?}");
            }
        }
        let area: f32 = quads.iter().map(|q| q.rect.width * q.rect.height).sum();
        assert!((area - 150.0 * 40.0).abs() < 0.01, "{area}");
    }

    #[test]
    fn colors_cycle_after_four_depths() {
        let rows = lines(1);
        let blocks: Vec<CodeBlock> = (1..=5)
            .map(|depth| block(0..=1, depth, depth * 2))
            .collect();
        let mut spans = Vec::new();
        let edges = place(&rows).edges(&blocks);
        row_spans(&blocks, &edges, &COLORS, rows[0], &mut spans);
        let middle = spans.iter().map(|s| s.2).nth(4);
        assert_eq!(middle, Some(COLORS[0]));
    }

    #[test]
    fn virtual_rows_above_the_first_line_stay_out() {
        let rows = [
            ViewRow::Virtual { line: 1, index: 0 },
            ViewRow::Line { line: 1, part: 0 },
            ViewRow::Virtual { line: 2, index: 0 },
            ViewRow::Line { line: 2, part: 0 },
        ];
        let blocks = [block(1..=2, 1, 0)];
        let quads = quads(&blocks, &place(&rows));
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].rect, Rect::new(100.0, 10.0, 200.0, 30.0));
    }

    #[test]
    fn the_rule_runs_down_the_cursor_blocks_left_edge() {
        let rows = lines(6);
        let blocks = [block(0..=5, 1, 0), block(1..=4, 2, 4)];
        let rule = rule(&blocks, &blocks[1], &place(&rows));
        assert_eq!(rule, Some(Rect::new(128.0, 10.0, 1.0, 40.0)));
        let gone = block(9..=12, 1, 0);
        assert_eq!(super::rule(&blocks, &gone, &place(&rows)), None);
    }
}
