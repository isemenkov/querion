use std::ops;
use std::sync::Arc;

use querion_core::grapheme::next_grapheme_boundary;
use querion_core::line_table::{LineSpan, LineTable};
use querion_core::{Range, RopeSlice};
use querion_editor::{
    Conflict, DiffMark, Document, DocumentId, Editor, EndOfLine, Focus, FollowX, Inlay,
    InlayContent, JumpMark, LineInfo, LogView, Marker, Mode, ROW_UNITS, Role, RowMap, Stage, Top,
    View, ViewId, ViewRow, ViewRows, VirtualRow, conflicts_in, cursor_position, inlay_on_row,
};
use querion_render::{Carets, ColorSpan, Face, Layer, Quad, Rect, Rgba, Shape, TextRun};

use crate::component::{Component, Frame, Size, Viewport, clipped, is_empty, push_clipped};
use crate::graph;
use crate::guides::{Cells, Pen};
use crate::icons::Icon;
use crate::inlay_map::{InlayMap, NO_INLAYS, insert_inlays};
use crate::lines::{Lines, Shaped};

/// Above the first line; the gutter left of the text keeps it off the
/// pane's edge.
pub(crate) const TOP_PADDING: f32 = 4.0;
const BAR_WIDTH: f32 = 2.0;
const UNDERLINE: f32 = 2.0;

/// How an underline is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stroke {
    Solid,
    /// One dash per cell of the text grid, three quarters of the cell
    /// wide and centred in it, cut to the range.
    Dashed,
}
/// Cells between a line's text and the diagnostic after it.
const END_OF_LINE_GAP: f32 = 2.0;
/// The fewest cells the diagnostic after a line is drawn in.
const END_OF_LINE_ROOM: f32 = 8.0;
const ELLIPSIS: &str = "…";
/// Between a text inlay's box and its row's top and bottom.
const INLAY_INSET: f32 = 2.0;
const INLAY_RADIUS: f32 = 3.0;
/// A swatch's square side, of its cell's width.
const SWATCH_FILL: f32 = 0.7;
const SWATCH_BORDER: f32 = 1.0;

/// A view's text, search hits, selections, diagnostics and cursors from
/// the top line the view holds. Unfocused, it draws no current line and its cursors as steady
/// blocks in the secondary cursor color.
#[derive(Debug, Clone, Copy)]
pub struct EditorPane {
    view: ViewId,
    focused: bool,
}

impl EditorPane {
    #[must_use]
    pub const fn new(view: ViewId, focused: bool) -> Self {
        Self { view, focused }
    }

    #[must_use]
    pub const fn view(&self) -> ViewId {
        self.view
    }

    /// Whole lines that fit `area`.
    #[must_use]
    pub fn rows(area: Rect, line_height: f32) -> usize {
        rows_in(area, line_height, f32::floor)
    }

    /// Whole cells that fit `area`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn columns(area: Rect, cell_width: f32) -> usize {
        if cell_width <= 0.0 {
            return 0;
        }
        (area.width / cell_width).max(0.0).floor() as usize
    }

    pub(crate) fn viewport(self, area: Rect, frame: &Frame<'_>) -> Viewport {
        Viewport {
            view: self.view,
            rows: Self::rows(area, frame.line_height),
            columns: Self::columns(area, frame.cell_width),
            width: area.width.max(0.0),
        }
    }

    /// What the view's text drew in `area` with its lines `shaped`: the
    /// primary cursor's block from its line's start and the widest line.
    pub(crate) fn follow(
        self,
        editor: &Editor,
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<FollowX> {
        let document = document_of(editor, self.view)?;
        let text = document.text().slice(..);
        let view = editor.view(self.view).ok()?;
        let pos = cursor_position(text, view.selection().primary());
        let line = text.char_to_line(pos);
        let table = LineTable::new(text, line..line + 1);
        let rows = Rows::new(view, text, shaped, screen, &table, area, frame);
        let cursor = rows
            .row_at(pos)
            .map(|row| rows.block_x(&row, pos, frame.cell_width));
        Some(FollowX {
            cursor,
            width: area.width.max(0.0),
            widest: rows.widest(),
            cell: frame.cell_width,
        })
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn rows_in(area: Rect, line_height: f32, round: fn(f32) -> f32) -> usize {
    if line_height <= 0.0 {
        return 0;
    }
    round(((area.height - TOP_PADDING) / line_height).max(0.0)) as usize
}

#[cfg(test)]
thread_local! {
    /// The screens built on this thread.
    pub(crate) static SCREENS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The rows of a view drawn in an area, the last one maybe cut. It
/// holds no borrow of the editor, so a frame keeps it from `shape` to
/// `render`: it does not depend on how far the view is scrolled
/// sideways, the one thing that changes between them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Screen {
    pub(crate) lines: usize,
    /// The first drawn row.
    pub(crate) top: Top,
    pub(crate) rows: Vec<ViewRow>,
    /// Each drawn row as `Top` counts it.
    tops: Vec<Top>,
    /// Each drawn text row's char offsets from its line's start, its
    /// line's content end on its last row, and whether it is that row.
    pub(crate) spans: Vec<(usize, usize, bool)>,
    /// Whether the view wraps its lines.
    pub(crate) wraps: bool,
    /// Each drawn row's top, below the gap above it.
    pub(crate) ys: Vec<f32>,
    /// The gap above each drawn row in units, of the code blocks ending
    /// above it, of the separator between siblings and of those
    /// starting on it; none above the first.
    pub(crate) gaps: Vec<(usize, usize, usize)>,
    /// The row above the first drawn one, when there is one.
    pub(crate) above: Option<ViewRow>,
    /// The first row's top.
    pub(crate) origin: f32,
    pub(crate) line_height: f32,
    /// Whether the last drawn row is the view's last.
    pub(crate) end: bool,
    /// The inlays on the drawn lines in the order they show, and each
    /// drawn row's map of those it shows; no maps without inlays.
    pub(crate) inlays: Arc<[Inlay]>,
    pub(crate) maps: Vec<InlayMap>,
}

impl Screen {
    /// The view's rows in `area`, the offsets of the lines they may show
    /// read in one pass over the text.
    pub(crate) fn new(editor: &Editor, id: ViewId, area: Rect, line_height: f32) -> Option<Self> {
        #[cfg(test)]
        SCREENS_BUILT.with(|built| built.set(built.get() + 1));
        let view = editor.view(id).ok()?;
        let layout = editor.view_rows(id).ok()?;
        let top = layout.clamp(view.anchor());
        let most = rows_in(area, line_height, f32::ceil) + 1;
        let layout = layout.with_lines(top.line..top.line.saturating_add(most));
        let mut screen = Self::from_layout(&layout, top, area, line_height);
        screen.place_inlays(editor, id, layout.text());
        Some(screen)
    }

    /// The inlays of the drawn lines placed on their rows; none in the
    /// git log and on conflict marker lines.
    fn place_inlays(&mut self, editor: &Editor, id: ViewId, text: RopeSlice<'_>) {
        if crate::gutter::log_of(editor, id).is_some() {
            return;
        }
        let inlays = editor.inlays(id, self.lines());
        let Ok(view) = editor.view(id) else {
            return;
        };
        if inlays.is_empty() {
            return;
        }
        let markers = markers(editor, view.document(), self.lines());
        let lines = text.len_lines();
        self.maps = self
            .rows
            .iter()
            .zip(&self.spans)
            .map(|(row, &(s, e, last))| {
                let ViewRow::Line { line, .. } = *row else {
                    return InlayMap::default();
                };
                if line >= lines || markers.iter().any(|&(at, _)| at == line) {
                    return InlayMap::default();
                }
                let start = text.line_to_char(line);
                let next = if line + 1 < lines {
                    text.line_to_char(line + 1)
                } else {
                    text.len_chars() + 1
                };
                let first = inlays.partition_point(|inlay| inlay.pos < start + s);
                InlayMap::new(
                    inlays[first..]
                        .iter()
                        .enumerate()
                        .take_while(|(_, inlay)| {
                            inlay.pos < next && (last || inlay.pos <= start + e)
                        })
                        .map(|(k, inlay)| (first + k, (inlay.pos - start).min(e), inlay))
                        .filter(|&(_, at, inlay)| inlay_on_row(at, inlay.affinity, (s, e), last))
                        .map(|(index, at, inlay)| (index, at - s, inlay)),
                )
            })
            .collect();
        self.inlays = inlays;
    }

    /// Drawn row `n`'s inlays.
    pub(crate) fn map(&self, n: usize) -> &InlayMap {
        self.maps.get(n).unwrap_or(&NO_INLAYS)
    }

    #[allow(clippy::cast_precision_loss)]
    fn from_layout(layout: &ViewRows<'_>, top: Top, area: Rect, line_height: f32) -> Self {
        let origin = area.y + TOP_PADDING;
        let bottom = area.y + area.height;
        let unit = line_height / ROW_UNITS as f32;
        let (mut rows, mut tops, mut ys, mut gaps) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut at, mut y, mut end) = (top, origin, false);
        while line_height > 0.0 && y < bottom {
            let gap = if rows.is_empty() {
                (0, 0, 0)
            } else {
                layout.gap(at)
            };
            y += (gap.0 + gap.1 + gap.2) as f32 * unit;
            if y >= bottom {
                break;
            }
            rows.push(layout.at(at));
            tops.push(at);
            ys.push(y);
            gaps.push(gap);
            y += line_height;
            let next = layout.forward(at, 1);
            if next == at {
                end = true;
                break;
            }
            at = next;
        }
        let above = (top != layout.first()).then(|| layout.at(layout.backward(top, 1)));
        let spans = rows
            .iter()
            .map(|row| match *row {
                ViewRow::Line { line, part } => {
                    let (start, end) = layout.span(line, part);
                    (start, end, part + 1 >= layout.parts(line))
                }
                ViewRow::Virtual { .. } => (0, 0, true),
            })
            .collect();
        Self {
            lines: layout.lines(),
            top,
            rows,
            tops,
            spans,
            wraps: layout.wraps(),
            ys,
            gaps,
            above,
            origin,
            line_height,
            end,
            inlays: Arc::new([]),
            maps: Vec::new(),
        }
    }

    /// The top of drawn row `n`, which may lie outside the drawn rows:
    /// rows above them and below them one line height apart.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)]
    pub(crate) fn y(&self, n: isize) -> f32 {
        let len = self.ys.len() as isize;
        match usize::try_from(n) {
            Ok(at) if n < len => self.ys[at],
            _ if n < 0 || len == 0 => {
                self.ys.first().copied().unwrap_or(self.origin) + n as f32 * self.line_height
            }
            _ => self.ys[self.ys.len() - 1] + (n - len + 1) as f32 * self.line_height,
        }
    }

    /// The bottom of the row above drawn row `n`: where a mark over rows
    /// up to `n` ends, leaving out the gap above `n`.
    pub(crate) fn bottom_above(&self, n: isize) -> f32 {
        self.y(n - 1) + self.line_height
    }

    /// Whether drawn row `n` has a gap above it.
    pub(crate) fn gap_above(&self, n: usize) -> bool {
        self.gaps
            .get(n)
            .is_some_and(|&(ends, between, starts)| ends + between + starts > 0)
    }

    /// The drawn row showing the first row of `line`.
    pub(crate) fn n_of(&self, line: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| *row == ViewRow::Line { line, part: 0 })
    }

    /// The drawn rows of `line`'s text with their parts.
    pub(crate) fn rows_of(&self, line: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter_map(move |(n, row)| match *row {
                ViewRow::Line { line: at, part } if at == line => Some((n, part)),
                _ => None,
            })
    }

    /// The drawn row of `at`, counted on from the drawn rows of its line
    /// when it is not drawn; -1 above them all, one past them below.
    #[allow(clippy::cast_possible_wrap)]
    pub(crate) fn index(&self, at: Top) -> isize {
        let found = self
            .tops
            .iter()
            .enumerate()
            .find(|(_, top)| top.line == at.line);
        if let Some((n, top)) = found {
            return n as isize + at.skip as isize - top.skip as isize;
        }
        let before = self.tops.first().is_none_or(|top| at.line < top.line);
        if before && !self.rows.is_empty() {
            -1
        } else {
            self.rows.len() as isize + 1
        }
    }

    /// The drawn lines; empty at the first line below the rows when they
    /// show none.
    pub(crate) fn lines(&self) -> ops::Range<usize> {
        let mut lines = self.rows.iter().filter_map(|row| match *row {
            ViewRow::Line { line, .. } => Some(line),
            ViewRow::Virtual { .. } => None,
        });
        if let Some(first) = lines.next() {
            first..lines.next_back().unwrap_or(first) + 1
        } else {
            let at = if self.top.line < self.lines {
                self.top.line
            } else {
                self.lines
            };
            at..at
        }
    }

    /// The `n`th drawn row's virtual row in the view's `map`, when it
    /// shows one.
    pub(crate) fn virtual_row<'m>(&self, map: &'m RowMap, n: usize) -> Option<&'m VirtualRow> {
        match *self.rows.get(n)? {
            ViewRow::Virtual { line, index } => map.virtual_row(line, index, self.lines),
            ViewRow::Line { .. } => None,
        }
    }
}

/// A virtual row's colors, by its spans' roles.
fn row_colors(row: &VirtualRow, frame: &Frame<'_>) -> Vec<ColorSpan> {
    row.spans
        .iter()
        .filter_map(|span| {
            let bytes = span.bytes.start.min(row.text.len())..span.bytes.end.min(row.text.len());
            if bytes.is_empty() {
                return None;
            }
            crate::popup::role_span(frame.theme, span.role, bytes, frame.theme.foreground)
        })
        .collect()
}

/// The background of a virtual row: its role's color, at a quarter of
/// its alpha but for the inline changes' colors, which are backgrounds
/// already.
pub(crate) fn row_background(role: Role, frame: &Frame<'_>) -> Option<Rgba> {
    let color = crate::popup::role_color(frame.theme, role)?;
    if matches!(role, Role::Diff { .. }) {
        return Some(color);
    }
    let Rgba([r, g, b, a]) = color;
    Some(Rgba([r, g, b, a / 4]))
}

/// The y of the `n`th line drawn in `area`.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn line_y(area: Rect, line_height: f32, n: usize) -> f32 {
    area.y + TOP_PADDING + n as f32 * line_height
}

impl Component for EditorPane {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Fill
    }

    fn viewports(&self, _editor: &Editor, area: Rect, frame: &Frame<'_>, out: &mut Vec<Viewport>) {
        out.push(self.viewport(area, frame));
    }

    fn follows(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        out: &mut Vec<(ViewId, FollowX)>,
    ) {
        let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) else {
            return;
        };
        if let Some(measured) = self.follow(editor, &screen, area, frame, shaped) {
            out.push((self.view, measured));
        }
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        if let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) {
            self.lines_in(editor, &screen, frame, lines);
        }
    }

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        if let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) {
            self.render_in(editor, &screen, area, frame, shaped, layer);
        }
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let screen = Screen::new(editor, self.view, area, frame.line_height)?;
        self.caret_in(editor, &screen, area, frame, shaped)
    }
}

impl EditorPane {
    /// Pushes what a view waiting for the file of a restored session
    /// says in place of its text, when it waits long enough.
    fn waiting_line(self, editor: &Editor, frame: &Frame<'_>, lines: &mut Lines) -> bool {
        if !editor.view_loading(self.view) {
            return false;
        }
        let Some(name) = editor.waiting_name(self.view) else {
            return false;
        };
        let says = format!("opening {name}…");
        let span = ColorSpan {
            bytes: 0..says.len(),
            color: frame.theme.status_inactive_foreground,
            face: Face::Regular,
        };
        lines.push_str_colored(0, &says, [span]);
        true
    }

    /// Pushes the text lines of `screen`, the view's rows.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn lines_in(
        self,
        editor: &Editor,
        screen: &Screen,
        frame: &Frame<'_>,
        lines: &mut Lines,
    ) {
        let Some(text) = text_of(editor, self.view) else {
            return;
        };
        let Ok(view) = editor.view(self.view) else {
            return;
        };
        if text.len_chars() == 0 && self.waiting_line(editor, frame, lines) {
            return;
        }
        let table = LineTable::new(text, screen.lines());
        if let Some(log) = crate::gutter::log_of(editor, self.view) {
            for (line, span) in screen.lines().filter_map(|n| Some((n, table.get(n)?))) {
                let content = table.content(span);
                let colors = log_colors(content, log.info(line), frame);
                lines.push_colored(line, content, colors);
            }
            return;
        }
        let grid = editor.grid_of_view(self.view);
        let spans = editor.highlights(self.view, screen.lines());
        let markers = markers(editor, view.document(), screen.lines());
        let labels = shown_labels(&editor.jump_marks(self.view), table.chars());
        let mut next = 0;
        for (n, &row) in screen.rows.iter().enumerate() {
            let line = match row {
                ViewRow::Line { line, .. } => line,
                ViewRow::Virtual { line, .. } => {
                    let shown = screen.virtual_row(view.rows(), n);
                    let text = shown.map_or("", |row| row.text.as_str());
                    let colors = shown.map_or_default(|row| row_colors(row, frame));
                    lines.push_str_colored(line, text, colors);
                    continue;
                }
            };
            let Some(span) = table.get(line) else {
                continue;
            };
            let (start, end, last) = screen.spans[n];
            let content = table.content(span);
            let whole = start == 0 && last;
            let (b0, b1) = if whole {
                (0, content.len_bytes())
            } else {
                (content.char_to_byte(start), content.char_to_byte(end))
            };
            if let Some(&(_, marker)) = markers.iter().find(|(at, _)| *at == line) {
                let marker = last.then_some(marker);
                push_marker(lines, line, content.byte_slice(b0..b1), marker, frame);
                continue;
            }
            let (from, to) = (span.byte + b0, span.byte + b1);
            while spans.get(next).is_some_and(|span| span.bytes.end <= from) {
                next += 1;
            }
            let grid_colors = grid.map(|grid| {
                crate::grid::colors(grid, line, content, frame)
                    .into_iter()
                    .filter_map(move |span| {
                        let bytes =
                            span.bytes.start.max(b0) - b0..span.bytes.end.min(b1).max(b0) - b0;
                        (!bytes.is_empty()).then_some(ColorSpan { bytes, ..span })
                    })
            });
            let colors = spans[next..]
                .iter()
                .take_while(|span| span.bytes.start < to)
                .filter_map(|span| {
                    let bytes = span.bytes.start.max(from) - from..span.bytes.end.min(to) - from;
                    if bytes.is_empty() {
                        return None;
                    }
                    frame
                        .theme
                        .syntax_span(span.highlight.name(), bytes, frame.theme.foreground)
                })
                .chain(grid_colors.into_iter().flatten());
            let row_end = if last {
                span.content_end
            } else {
                span.start + end
            };
            let hidden = covered(&labels, text, span, (span.start + start, row_end), |at| {
                content.char_to_byte(at - span.start) - b0
            });
            if !screen.map(n).is_empty() {
                let colors = hide(colors, &hidden);
                let row = Inlaid {
                    n,
                    line,
                    content,
                    start,
                    bytes: b0..b1,
                };
                push_inlaid(lines, screen, &row, colors, frame);
            } else if hidden.is_empty() {
                push_row(lines, line, span, content, b0..b1, colors);
            } else {
                push_row(lines, line, span, content, b0..b1, hide(colors, &hidden));
            }
        }
        for &(_, label, _) in &labels {
            lines.push(0, label.encode_utf8(&mut [0; 4]));
        }
        let after = end_of_lines(editor, self.view, screen);
        if !after.is_empty() {
            lines.push(0, ELLIPSIS);
        }
        for shown in &after {
            lines.push(shown.line, &end_of_line_text(shown, frame.options.icons));
        }
    }

    /// Draws `screen`, the view's rows in `area`.
    pub(crate) fn render_in(
        self,
        editor: &Editor,
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let (Some(document), Ok(view)) = (document_of(editor, self.view), editor.view(self.view))
        else {
            return;
        };
        let text = document.text().slice(..);
        if is_empty(area) {
            return;
        }
        let table = LineTable::new(text, screen.lines());
        let rows = Rows::new(view, text, shaped, screen, &table, area, frame);
        layer.base.color = frame.theme.background;
        rows.backgrounds(frame, &mut layer.base.quads);
        let selection = view.selection();
        let primary_line = rows
            .table
            .line_of(cursor_position(text, selection.primary()));
        if self.focused {
            for row in rows.rows_of(primary_line) {
                let rect = Rect::new(area.x, row.y, area.width, frame.line_height);
                push_clipped(&mut layer.base.quads, rect, frame.theme.current_line, area);
            }
        }
        rows.code_blocks(editor, self.view, self.focused, frame, layer);
        rows.changes(view, document, frame, &mut layer.under);
        rows.conflicts(editor, view.document(), frame, layer);
        if let Some(hits) = editor
            .search_hits()
            .filter(|hits| hits.document() == view.document())
        {
            let (from, to) = rows.visible();
            for &hit in &*hits.overlapping(from, to) {
                rows.spans(hit, frame.theme.search_hit, frame, &mut layer.under);
            }
        }
        let (from, to) = rows.visible();
        let (skipped, shown) = reaching(selection.ranges(), from, to);
        for &range in shown {
            rows.selection(range, frame, &mut layer.under);
        }
        if let Some(log) = crate::gutter::log_of(editor, self.view) {
            let whole = EditorPane::rows(area, frame.line_height).min(rows.count);
            rows.log_badges(log, whole, frame, layer);
        }
        for item in document.diagnostics() {
            if item.start <= to && item.end >= from {
                let color = frame.theme.severity(item.severity);
                let range = (item.start, item.end);
                rows.underline(range, Stroke::Dashed, color, frame, &mut layer.under);
            }
        }
        for (start, end) in editor.snippet_marks(self.view) {
            if start <= to && end >= from {
                let color = frame.theme.snippet_tabstop;
                rows.underline((start, end), Stroke::Solid, color, frame, &mut layer.under);
            }
        }
        rows.inlays(frame, &mut layer.shapes);
        rows.guides(frame, &mut layer.shapes);
        let marks = editor.jump_marks(self.view);
        rows.text(&marks, screen.rows.len(), frame, layer);
        let base = screen.rows.len() + shown_labels(&marks, rows.visible()).len();
        rows.end_of_lines(&end_of_lines(editor, self.view, screen), base, frame, layer);
        if self.focused && !frame.cursor_visible {
            return;
        }
        let insert = editor.mode() == Mode::Insert && self.focused;
        let log = crate::gutter::log_of(editor, self.view).is_some();
        for (n, &range) in shown.iter().enumerate() {
            let color = if self.focused && skipped + n == selection.primary_index() {
                frame.theme.cursor
            } else {
                frame.theme.secondary_cursor
            };
            let pos = cursor_position(text, range);
            let (rect, quads) = if insert {
                (rows.bar(pos), &mut layer.over)
            } else {
                (rows.block(pos, frame.cell_width), &mut layer.under)
            };
            if let Some(rect) = rect {
                push_clipped(quads, rect, color, area);
                if log
                    && !insert
                    && let Some(rect) = clipped(rect, area)
                {
                    layer.shapes.push(Shape::RoundBox {
                        rect,
                        radius: 0.0,
                        color,
                    });
                }
            }
        }
    }

    /// The primary cursor's block or bar in `screen`, cut to the pane;
    /// `None` when the view is not focused, a prompt or a picker has the
    /// input or the cursor is outside the pane.
    pub(crate) fn caret_in(
        self,
        editor: &Editor,
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        if !self.focused
            || editor.focused_on() != Focus::View(self.view)
            || editor.prompt().is_some()
            || editor.picker().is_some()
            || editor.explorer().is_some()
            || is_empty(area)
        {
            return None;
        }
        let document = document_of(editor, self.view)?;
        let text = document.text().slice(..);
        let view = editor.view(self.view).ok()?;
        let pos = cursor_position(text, view.selection().primary());
        let line = text.char_to_line(pos);
        let table = LineTable::new(text, line..line + 1);
        let rows = Rows::new(view, text, shaped, screen, &table, area, frame);
        let rect = if editor.mode() == Mode::Insert {
            rows.bar(pos)
        } else {
            rows.block(pos, frame.cell_width)
        }?;
        clipped(rect, area)
    }
}

/// The labels of `marks` at the chars `from..=to`, each with the char it
/// is drawn over and whether it is a preview.
/// The pieces of an underline over `lo..hi`: the whole span solid, or
/// dashes on the grid of `cell`-wide columns from x zero.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn strokes(stroke: Stroke, lo: f32, hi: f32, cell: f32) -> Vec<(f32, f32)> {
    if stroke == Stroke::Solid || cell <= 0.0 {
        return vec![(lo, hi)];
    }
    let (first, end) = ((lo / cell).floor() as i64, (hi / cell).ceil() as i64);
    (first..end)
        .filter_map(|k| {
            let left = k as f32 * cell;
            let a = (left + cell / 8.0).max(lo);
            let b = (left + cell * 7.0 / 8.0).min(hi);
            (b > a).then_some((a, b))
        })
        .collect()
}

fn shown_labels(marks: &[JumpMark], (from, to): (usize, usize)) -> Vec<(usize, char, bool)> {
    marks
        .iter()
        .filter_map(|mark| Some((mark.at, mark.label?, mark.preview)))
        .filter(|&(at, _, _)| from <= at && at <= to)
        .collect()
}

/// The bytes, by `byte_of` a char, of the graphemes labels cover on the
/// row holding the chars `from..to` of the line `span`, sorted.
fn covered(
    labels: &[(usize, char, bool)],
    text: RopeSlice<'_>,
    span: &LineSpan<'_>,
    (from, to): (usize, usize),
    byte_of: impl Fn(usize) -> usize,
) -> Vec<ops::Range<usize>> {
    let mut out: Vec<ops::Range<usize>> = labels
        .iter()
        .filter(|&&(at, _, _)| from <= at && at < to)
        .map(|&(at, _, _)| {
            let end = next_grapheme_boundary(text, at).min(span.content_end);
            byte_of(at)..byte_of(end)
        })
        .collect();
    out.sort_by_key(|bytes| bytes.start);
    out.dedup();
    out
}

/// `colors` with the bytes `hidden` cut out of them and drawn clear, so
/// a label drawn there is the only text.
fn hide(colors: impl Iterator<Item = ColorSpan>, hidden: &[ops::Range<usize>]) -> Vec<ColorSpan> {
    let mut out = Vec::new();
    for span in colors {
        let mut at = span.bytes.start;
        for cut in hidden
            .iter()
            .filter(|cut| cut.start < span.bytes.end && cut.end > span.bytes.start)
        {
            if cut.start > at {
                out.push(ColorSpan {
                    bytes: at..cut.start,
                    color: span.color,
                    face: span.face,
                });
            }
            at = at.max(cut.end);
        }
        if at < span.bytes.end {
            out.push(ColorSpan {
                bytes: at..span.bytes.end,
                color: span.color,
                face: span.face,
            });
        }
    }
    out.extend(hidden.iter().map(|cut| ColorSpan {
        bytes: cut.clone(),
        color: Rgba::new(0, 0, 0, 0),
        face: Face::Regular,
    }));
    out.sort_by_key(|span| span.bytes.start);
    out
}

/// What the drawn lines whose last row is drawn show after their text;
/// none in the git log.
fn end_of_lines<'e>(editor: &'e Editor, view: ViewId, screen: &Screen) -> Vec<EndOfLine<'e>> {
    if crate::gutter::log_of(editor, view).is_some() {
        return Vec::new();
    }
    let mut shown = editor
        .end_of_line_diagnostics(view, screen.lines())
        .unwrap_or_default();
    shown.retain(|after| screen.rows_of(after.line).any(|(n, _)| screen.spans[n].2));
    shown
}

/// The severity's icon, the message's first line and how many more
/// diagnostics the line has: `● unused variable (+2)`.
fn end_of_line_text(shown: &EndOfLine<'_>, icons: bool) -> String {
    let icon = Icon::for_severity(shown.severity).show(icons);
    let message = shown.message.trim();
    if shown.more > 0 {
        format!("{icon} {message} (+{})", shown.more)
    } else {
        format!("{icon} {message}")
    }
}

/// A drawn row with inlays: its index among the drawn rows, its line,
/// the line's content, the row's first char and its bytes of the line.
struct Inlaid<'a> {
    n: usize,
    line: usize,
    content: RopeSlice<'a>,
    start: usize,
    bytes: ops::Range<usize>,
}

/// The row's text with its inlays put in, `colors` in bytes of the row
/// moved with their chars.
fn push_inlaid(
    lines: &mut Lines,
    screen: &Screen,
    row: &Inlaid<'_>,
    colors: Vec<ColorSpan>,
    frame: &Frame<'_>,
) {
    let shown = String::from(row.content.byte_slice(row.bytes.clone()));
    let inserts = screen.map(row.n).inlays().map(|(at, index)| {
        let inlay = &screen.inlays[index];
        let byte = row.content.char_to_byte(row.start + at) - row.bytes.start;
        (byte, inlay.content.text(), inlay_span(inlay, frame))
    });
    let (shown, colors) = insert_inlays(&shown, colors, inserts);
    lines.push_str_colored(row.line, &shown, colors);
}

/// The color of an inlay's text: a text inlay's role, the theme's inlay
/// color for `Role::Text`; a swatch's spaces draw nothing.
fn inlay_span(inlay: &Inlay, frame: &Frame<'_>) -> ColorSpan {
    let color = match &inlay.content {
        InlayContent::Text {
            role: Role::Text, ..
        } => frame.theme.inlay_foreground,
        InlayContent::Text { role, .. } => {
            crate::popup::role_color(frame.theme, *role).unwrap_or(frame.theme.inlay_foreground)
        }
        InlayContent::Swatch { .. } => Rgba::new(0, 0, 0, 0),
    };
    ColorSpan {
        bytes: 0..0,
        color,
        face: Face::Regular,
    }
}

/// `color` at 70 % of its alpha.
#[allow(clippy::cast_possible_truncation)]
const fn faded(color: Rgba) -> Rgba {
    let Rgba([r, g, b, a]) = color;
    Rgba([r, g, b, (a as u16 * 7 / 10) as u8])
}

fn push_row(
    lines: &mut Lines,
    line: usize,
    span: &LineSpan<'_>,
    content: RopeSlice<'_>,
    bytes: ops::Range<usize>,
    colors: impl IntoIterator<Item = ColorSpan>,
) {
    if let Some(chunk) = span.chunk {
        lines.push_str_colored(line, &chunk[bytes], colors);
    } else {
        lines.push_colored(line, content.byte_slice(bytes), colors);
    }
}

/// The ranges, sorted and apart as a selection keeps them, that reach
/// the chars `from..=to`, and how many come before them.
fn reaching(ranges: &[Range], from: usize, to: usize) -> (usize, &[Range]) {
    let skipped = ranges.partition_point(|range| range.to() < from);
    let rest = &ranges[skipped..];
    (
        skipped,
        &rest[..rest.partition_point(|range| range.from() <= to)],
    )
}

/// Between a marker line's text and its badge.
const BADGE_GAP: &str = "  ";

/// The badge after a marker line: the side the marker opens.
const fn badge_text(marker: Marker) -> Option<&'static str> {
    match marker {
        Marker::Ours => Some("ours"),
        Marker::Base => Some("base"),
        Marker::Theirs => Some("theirs"),
        Marker::Separator => None,
    }
}

/// The marker lines among `lines` of the document's conflicts.
fn markers(
    editor: &Editor,
    document: DocumentId,
    lines: ops::Range<usize>,
) -> Vec<(usize, Marker)> {
    conflicts_in(editor.git_conflicts(document), lines.clone())
        .iter()
        .flat_map(Conflict::markers)
        .filter(|(line, _)| lines.contains(line))
        .collect()
}

/// A marker line dimmed, its badge's text after it dark on the badge;
/// a row of it before its last has no badge.
fn push_marker(
    lines: &mut Lines,
    line: usize,
    text: RopeSlice<'_>,
    marker: Option<Marker>,
    frame: &Frame<'_>,
) {
    let dim = frame
        .theme
        .syntax_style("comment")
        .and_then(|style| style.color)
        .unwrap_or(frame.theme.status_inactive_foreground);
    let mut shown = String::from(text);
    let mut colors = vec![ColorSpan {
        bytes: 0..shown.len(),
        color: dim,
        face: Face::Regular,
    }];
    if let Some(badge) = marker.and_then(badge_text) {
        shown.push_str(BADGE_GAP);
        let start = shown.len();
        shown.push_str(badge);
        colors.push(ColorSpan {
            bytes: start..shown.len(),
            color: frame.theme.background,
            face: Face::Regular,
        });
    }
    lines.push_colored(line, RopeSlice::from(shown.as_str()), colors);
}

/// A log line's colors: refs dark on their badges, the author, date and
/// hash columns dim.
fn log_colors(line: RopeSlice<'_>, info: Option<&LineInfo>, frame: &Frame<'_>) -> Vec<ColorSpan> {
    let Some(info) = info else {
        return Vec::new();
    };
    let chars = line.len_chars();
    let byte = |char: usize| line.char_to_byte(char.min(chars));
    let mut colors: Vec<ColorSpan> = info
        .refs
        .iter()
        .filter(|(range, _)| range.end <= chars)
        .map(|(range, _)| ColorSpan {
            bytes: byte(range.start)..byte(range.end),
            color: frame.theme.background,
            face: Face::Regular,
        })
        .collect();
    if let Some(right) = info.right.filter(|&right| right < chars) {
        colors.push(ColorSpan {
            bytes: byte(right)..line.len_bytes(),
            color: frame.theme.status_inactive_foreground,
            face: Face::Regular,
        });
    }
    colors
}

fn text_of(editor: &Editor, view: ViewId) -> Option<RopeSlice<'_>> {
    document_of(editor, view).map(|document| document.text().slice(..))
}

pub(crate) fn document_of(editor: &Editor, view: ViewId) -> Option<&Document> {
    let view = editor.view(view).ok()?;
    editor.document(view.document()).ok()
}

/// The pane's drawn rows with their screen places.
struct Rows<'a> {
    text: RopeSlice<'a>,
    shaped: &'a Shaped<'a>,
    screen: &'a Screen,
    map: &'a RowMap,
    table: &'a LineTable<'a>,
    /// The drawn lines.
    lines: ops::Range<usize>,
    count: usize,
    origin: (f32, f32),
    line_height: f32,
    clip: Rect,
}

/// One drawn row of a line: char offsets of its start, its end (the
/// line's content end on its last row) and the line's break end on its
/// last row, and its carets.
struct Row<'a> {
    y: f32,
    start: usize,
    content_end: usize,
    end: usize,
    last: bool,
    carets: &'a Carets,
    inlays: &'a InlayMap,
}

impl Row<'_> {
    /// The left edge of the char `pos`, after the inlays before it.
    fn x(&self, pos: usize) -> f32 {
        self.carets.x(self.inlays.start(pos - self.start))
    }

    /// The right edge of the char before `pos`, before the inlays at
    /// `pos`.
    fn x_end(&self, pos: usize) -> f32 {
        self.carets.x(self.inlays.end(pos - self.start))
    }

    /// Where text typed at `pos` shows.
    fn x_caret(&self, pos: usize) -> f32 {
        self.carets.x(self.inlays.caret(pos - self.start))
    }

    /// The edges of the chars `a..b` of the range `from..to` on the row:
    /// over the inlays at `a` and at `b` where the range goes on past
    /// them.
    fn span_x(&self, (from, to): (usize, usize), (a, b): (usize, usize)) -> (f32, f32) {
        let x1 = if from < a { self.x_end(a) } else { self.x(a) };
        let x2 = if to > b { self.x(b) } else { self.x_end(b) };
        (x1, x2)
    }
}

impl<'a> Rows<'a> {
    fn new(
        view: &'a View,
        text: RopeSlice<'a>,
        shaped: &'a Shaped<'a>,
        screen: &'a Screen,
        table: &'a LineTable<'a>,
        area: Rect,
        frame: &Frame<'_>,
    ) -> Self {
        Self {
            text,
            shaped,
            screen,
            map: view.rows(),
            table,
            lines: screen.lines(),
            count: screen.rows.len().min(shaped.len()),
            origin: (area.x - view.left(), line_y(area, frame.line_height, 0)),
            line_height: frame.line_height,
            clip: area,
        }
    }

    fn y_of(&self, n: usize) -> f32 {
        self.screen.y(n.cast_signed())
    }

    /// Each drawn virtual row's background across the pane and its marks
    /// under their text.
    fn backgrounds(&self, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        for n in 0..self.count {
            let Some(row) = self.screen.virtual_row(self.map, n) else {
                continue;
            };
            let y = self.y_of(n);
            if let Some(color) = row.background.and_then(|role| row_background(role, frame)) {
                let rect = Rect::new(self.clip.x, y, self.clip.width, self.line_height);
                push_clipped(quads, rect, color, self.clip);
            }
            let Some(shaped) = self.shaped.get(n).filter(|_| !row.marks.is_empty()) else {
                continue;
            };
            let carets = shaped.carets();
            let char_at = |byte: usize| row.text.get(..byte).map_or(0, |text| text.chars().count());
            for mark in &row.marks {
                let Some(color) = crate::popup::role_color(frame.theme, mark.role) else {
                    continue;
                };
                let (x1, x2) = (
                    carets.x(char_at(mark.bytes.start)),
                    carets.x(char_at(mark.bytes.end)),
                );
                let rect = Rect::new(
                    self.origin.0 + x1.min(x2),
                    y,
                    (x2 - x1).abs(),
                    self.line_height,
                );
                push_clipped(quads, rect, color, self.clip);
            }
        }
    }

    /// The view's code blocks tinted by depth under the drawn rows, in
    /// the layer's base, and in the focused view a rule beside the
    /// cursor's block.
    fn code_blocks(
        &self,
        editor: &Editor,
        view: ViewId,
        focused: bool,
        frame: &Frame<'_>,
        layer: &mut Layer,
    ) {
        let above = match self.screen.above {
            Some(ViewRow::Line { line, .. }) => line,
            Some(ViewRow::Virtual { line, .. }) => line.saturating_sub(1),
            None => self.lines.start,
        };
        let found = editor.code_blocks(view, above.min(self.lines.start)..self.lines.end);
        let place = crate::code_block::Place {
            rows: &self.screen.rows[..self.count],
            ys: &self.screen.ys[..self.count],
            gaps: &self.screen.gaps[..self.count],
            line_height: self.line_height,
            clip: self.clip,
            origin: self.origin.0,
            cell: frame.cell_width,
            end: self.screen.end && self.count == self.screen.rows.len(),
        };
        crate::code_block::tints(
            &found.blocks,
            &place,
            &frame.theme.code_blocks,
            &mut layer.base.quads,
        );
        if focused && let Some(cursor) = &found.cursor {
            let gap = crate::gutter::Gutter::gap_for(editor, view, frame);
            let clip = Rect::new(
                self.clip.x - gap,
                self.clip.y,
                self.clip.width + gap,
                self.clip.height,
            );
            for rect in crate::code_block::rule(&found.blocks, cursor, &place) {
                push_clipped(&mut layer.under, rect, frame.theme.code_block_scope, clip);
            }
        }
    }

    /// The inline changes on the drawn lines against the view's base: the
    /// lines of added and changed hunks on the new lines' background
    /// across the pane, their changed words marked.
    fn changes(&self, view: &View, document: &Document, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let Some(base) = view.changes_base() else {
            return;
        };
        let Some(changes) = document.git_changes() else {
            return;
        };
        for hunk in changes.shown_in(base, self.lines.clone()) {
            let staged = hunk.stage == Stage::Staged;
            let line_color = frame.theme.diff_mark(DiffMark::New, staged);
            let word_color = frame.theme.diff_mark(DiffMark::NewWord, staged);
            let from = hunk.current.start.max(self.lines.start);
            let to = hunk.current.end.min(self.lines.end);
            for line in from..to {
                let Some(span) = self.table.get(line) else {
                    continue;
                };
                let runs = hunk
                    .words
                    .as_ref()
                    .and_then(|words| words.new.get(line - hunk.current.start));
                for row in self.rows_of(line) {
                    let rect = Rect::new(self.clip.x, row.y, self.clip.width, self.line_height);
                    push_clipped(quads, rect, line_color, self.clip);
                    for run in runs.into_iter().flatten() {
                        let run = (span.start + run.start, span.start + run.end);
                        let a = run.0.clamp(row.start, row.content_end);
                        let b = run.1.clamp(row.start, row.content_end);
                        if a < b {
                            let (x1, x2) = row.span_x(run, (a, b));
                            self.span(&row, x1, x2, word_color, quads);
                        }
                    }
                }
            }
        }
    }

    /// The merge conflicts on the drawn lines: each side's lines on its
    /// background across the pane, a badge under the side's name after
    /// each marker that opens one.
    fn conflicts(
        &self,
        editor: &Editor,
        document: DocumentId,
        frame: &Frame<'_>,
        layer: &mut Layer,
    ) {
        let theme = frame.theme;
        for conflict in conflicts_in(editor.git_conflicts(document), self.lines.clone()) {
            let sides = [
                (Some(&conflict.ours), theme.conflict_ours_background),
                (conflict.base.as_ref(), theme.conflict_base_background),
                (Some(&conflict.theirs), theme.conflict_theirs_background),
            ];
            for (lines, color) in sides {
                for line in lines.into_iter().flat_map(Clone::clone) {
                    for row in self.rows_of(line) {
                        let rect = Rect::new(self.clip.x, row.y, self.clip.width, self.line_height);
                        push_clipped(&mut layer.under, rect, color, self.clip);
                    }
                }
            }
            for (line, marker) in conflict.markers() {
                let last = self.rows_of(line).into_iter().find(|row| row.last);
                let (Some(badge), Some(row)) = (badge_text(marker), last) else {
                    continue;
                };
                let start = row.content_end + BADGE_GAP.len();
                let end = start + badge.len();
                layer.shapes.push(graph::badge(
                    self.origin.0 + row.x(start),
                    self.origin.0 + row.x(end),
                    row.y,
                    self.line_height,
                    theme.conflict,
                ));
            }
        }
    }

    /// A badge under each ref of the git log's first `whole` drawn
    /// lines.
    fn log_badges(&self, log: LogView<'_>, whole: usize, frame: &Frame<'_>, layer: &mut Layer) {
        let shown = self.lines.clone();
        for line in shown.start..shown.end.min(shown.start + whole) {
            let first = self.rows_of(line).into_iter().next();
            let (Some(row), Some(info)) = (first, log.info(line)) else {
                continue;
            };
            for (range, kind) in &info.refs {
                let (a, b) = (row.start + range.start, row.start + range.end);
                if b > row.content_end {
                    continue;
                }
                layer.shapes.push(graph::badge(
                    self.origin.0 + row.x(a),
                    self.origin.0 + row.x(b),
                    row.y,
                    frame.line_height,
                    graph::badge_color(frame.theme, *kind),
                ));
            }
        }
    }

    /// The `n`th drawn row, when it shows text of `line`.
    fn row_n(&self, n: usize, line: usize) -> Option<Row<'a>> {
        if n >= self.count {
            return None;
        }
        let shaped = self.shaped.get(n)?;
        let span = self.table.get(line)?;
        let (start, end, last) = self.screen.spans[n];
        let content_end = if last {
            span.content_end
        } else {
            span.start + end
        };
        Some(Row {
            y: self.y_of(n),
            start: span.start + start,
            content_end,
            end: if last { span.end } else { content_end },
            last,
            carets: shaped.carets(),
            inlays: self.screen.map(n),
        })
    }

    /// The drawn rows of `line`.
    fn rows_of(&self, line: usize) -> Vec<Row<'a>> {
        self.screen
            .rows_of(line)
            .filter_map(|(n, _)| self.row_n(n, line))
            .collect()
    }

    /// The drawn row holding the char `pos`; a row's end is the next
    /// row's start but on the line's last row.
    fn row_at(&self, pos: usize) -> Option<Row<'a>> {
        self.rows_of(self.table.line_of(pos))
            .into_iter()
            .find(|row| row.start <= pos && (pos < row.content_end || row.last))
    }

    fn rect(&self, row: &Row, x1: f32, x2: f32) -> Rect {
        Rect::new(
            self.origin.0 + x1.min(x2),
            row.y,
            (x2 - x1).abs(),
            self.line_height,
        )
    }

    fn span(&self, row: &Row, x1: f32, x2: f32, color: Rgba, quads: &mut Vec<Quad>) {
        push_clipped(quads, self.rect(row, x1, x2), color, self.clip);
    }

    /// The chars of the drawn lines.
    fn visible(&self) -> (usize, usize) {
        self.table.chars()
    }

    /// Ranges longer than one grapheme, line by line; a selected line
    /// break adds a cell at the line end.
    fn selection(&self, range: Range, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let (from, to) = (range.from(), range.to());
        if from == to || next_grapheme_boundary(self.text, from) >= to {
            return;
        }
        self.spans(range, frame.theme.selection, frame, quads);
    }

    /// `range` line by line in `color`; a line break in it adds a cell at
    /// the line end.
    fn spans(&self, range: Range, color: Rgba, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let (from, to) = (range.from(), range.to());
        if from == to {
            return;
        }
        let first = self.table.line_of(from).max(self.lines.start);
        let last = self.table.line_of(to - 1).min(self.lines.end);
        for line in first..=last {
            for row in self.rows_of(line) {
                let (a, b) = (from.max(row.start), to.min(row.content_end));
                if a < b {
                    let (x1, x2) = row.span_x((from, to), (a, b));
                    self.span(&row, x1, x2, color, quads);
                }
                if row.last && to > row.content_end && from < row.end && row.end > row.content_end {
                    let x = row.x(row.content_end);
                    self.span(&row, x, x + frame.cell_width, color, quads);
                }
            }
        }
    }

    /// A line under the chars `start..end`, row by row; under one cell
    /// where the range is empty or covers only a line break.
    fn underline(
        &self,
        (start, end): (usize, usize),
        stroke: Stroke,
        color: Rgba,
        frame: &Frame<'_>,
        quads: &mut Vec<Quad>,
    ) {
        let start_line = self.table.line_of(start);
        let first = start_line.max(self.lines.start);
        let last_char = if end > start { end - 1 } else { end };
        let last = self.table.line_of(last_char).min(self.lines.end);
        for line in first..=last {
            for row in self.rows_of(line) {
                let (a, b) = (start.max(row.start), end.min(row.content_end));
                let holds_start = row.start <= start && (start < row.content_end || row.last);
                let (x1, x2) = if a < b {
                    row.span_x((start, end), (a, b))
                } else if line == start_line && holds_start {
                    let at = start.clamp(row.start, row.content_end);
                    (row.x(at), row.x(at) + frame.cell_width)
                } else {
                    continue;
                };
                let y = row.y + self.line_height - UNDERLINE;
                let (lo, hi) = (x1.min(x2), x1.max(x2));
                for (a, b) in strokes(stroke, lo, hi, frame.cell_width) {
                    let rect = Rect::new(self.origin.0 + a, y, b - a, UNDERLINE);
                    push_clipped(quads, rect, color, self.clip);
                }
            }
        }
    }

    /// The block's edges from its line's start, as `block`.
    fn block_x(&self, row: &Row, pos: usize, cell: f32) -> (f32, f32) {
        let x1 = row.x(pos);
        let x2 = if pos < row.content_end {
            row.x_end(next_grapheme_boundary(self.text, pos).min(row.content_end))
        } else {
            x1 + cell
        };
        let x2 = if (x2 - x1).abs() > 0.0 { x2 } else { x1 + cell };
        (x1, x2)
    }

    /// Over the grapheme at `pos`, or one cell on a line break or the end.
    fn block(&self, pos: usize, cell: f32) -> Option<Rect> {
        let row = self.row_at(pos)?;
        let (x1, x2) = self.block_x(&row, pos, cell);
        Some(self.rect(&row, x1, x2))
    }

    /// The drawn rows' text, the targets of the labels, and each label on
    /// the cell of its mark, its text the frame's line `base` and on:
    /// a live one over its own background, a preview one dimmed.
    fn text(&self, marks: &[JumpMark], base: usize, frame: &Frame<'_>, layer: &mut Layer) {
        let first = self.shaped.lines().start;
        let mut from = 0;
        for n in 1..=self.count {
            if n < self.count && !self.screen.gap_above(n) {
                continue;
            }
            layer.text.push(TextRun {
                lines: first + from..first + n,
                origin: (self.origin.0, self.y_of(from)),
                clip: self.clip,
                color: frame.theme.foreground,
            });
            from = n;
        }
        for range in marks.iter().filter_map(|mark| mark.target) {
            self.spans(range, frame.theme.jump_target, frame, &mut layer.under);
        }
        let labels = shown_labels(marks, self.visible());
        for (k, &(at, _, preview)) in labels.iter().enumerate() {
            let n = base + k;
            if self.shaped.get(n).is_none() {
                continue;
            }
            let Some(row) = self.row_at(at) else {
                continue;
            };
            let (x1, x2) = self.block_x(&row, at, frame.cell_width);
            let color = if preview {
                frame.theme.jump_label_preview
            } else {
                push_clipped(
                    &mut layer.under,
                    self.rect(&row, x1, x2),
                    frame.theme.jump_label_background,
                    self.clip,
                );
                frame.theme.jump_label
            };
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (self.origin.0 + x1, row.y),
                clip: self.clip,
                color,
            });
        }
    }

    /// Each line's diagnostic after its last row's text, the frame's
    /// line `base` the `…` and those after it the texts in order: two
    /// cells after the text, cut with `…` at the pane's right edge, left
    /// out with less than [`END_OF_LINE_ROOM`] cells there.
    fn end_of_lines(
        &self,
        shown: &[EndOfLine<'_>],
        base: usize,
        frame: &Frame<'_>,
        layer: &mut Layer,
    ) {
        let Some(ellipsis) = self.shaped.get(base).filter(|_| !shown.is_empty()) else {
            return;
        };
        let first = self.shaped.lines().start;
        let right = self.clip.x + self.clip.width;
        for (k, after) in shown.iter().enumerate() {
            let n = base + 1 + k;
            let Some(line) = self.shaped.get(n) else {
                continue;
            };
            let Some(row) = self.rows_of(after.line).into_iter().find(|row| row.last) else {
                continue;
            };
            let x = self.origin.0 + row.x(row.content_end) + END_OF_LINE_GAP * frame.cell_width;
            let room = right - x;
            if room < END_OF_LINE_ROOM * frame.cell_width {
                continue;
            }
            let color = faded(frame.theme.severity(after.severity));
            let width = if line.width() <= room {
                room
            } else {
                let carets = line.carets();
                let fits = room - ellipsis.width();
                let mut cut = carets.offset(fits);
                while cut > 0 && carets.x(cut) > fits {
                    cut -= 1;
                }
                let end = carets.x(cut);
                layer.text.push(TextRun {
                    lines: first + base..first + base + 1,
                    origin: (x + end, row.y),
                    clip: self.clip,
                    color,
                });
                end
            };
            let Some(clip) = clipped(Rect::new(x, row.y, width, self.line_height), self.clip)
            else {
                continue;
            };
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (x, row.y),
                clip,
                color,
            });
        }
    }

    /// A box under each text inlay on the drawn rows, and each swatch's
    /// square: its color made opaque, with a border so a color close to
    /// the background still shows.
    /// The guides of each drawn virtual row, from its shaped text, in
    /// their roles' colors.
    fn guides(&self, frame: &Frame<'_>, shapes: &mut Vec<Shape>) {
        for n in 0..self.count {
            let Some(row) = self
                .screen
                .virtual_row(self.map, n)
                .filter(|row| !row.guides.is_empty())
            else {
                continue;
            };
            let Some(carets) = self.shaped.get(n).map(|line| line.carets()) else {
                continue;
            };
            let top = self.y_of(n);
            for guide in &row.guides {
                let Some(color) = crate::popup::role_color(frame.theme, guide.role) else {
                    continue;
                };
                let at = row
                    .text
                    .get(..guide.byte)
                    .map_or(0, |text| text.chars().count());
                let pen = Pen {
                    color,
                    scale: frame.scale,
                    clip: self.clip,
                };
                let cells = Cells {
                    edges: [0, 1, 2].map(|k| self.origin.0 + carets.x(at + k)),
                    top,
                    height: self.line_height,
                };
                pen.draw(guide.guide, cells, shapes);
            }
        }
    }

    fn inlays(&self, frame: &Frame<'_>, shapes: &mut Vec<Shape>) {
        for n in 0..self.count {
            let map = self.screen.map(n);
            if map.is_empty() {
                continue;
            }
            let Some(carets) = self.shaped.get(n).map(|line| line.carets()) else {
                continue;
            };
            let y = self.y_of(n);
            for placed in map.placed() {
                let x = self.origin.0 + carets.x(placed.shaped.start);
                match &self.screen.inlays[placed.index].content {
                    InlayContent::Text { .. } => {
                        let width = carets.x(placed.shaped.end) - carets.x(placed.shaped.start);
                        let rect = Rect::new(
                            x,
                            y + INLAY_INSET,
                            width,
                            self.line_height - 2.0 * INLAY_INSET,
                        );
                        if let Some(rect) = clipped(rect, self.clip) {
                            shapes.push(Shape::RoundBox {
                                rect,
                                radius: INLAY_RADIUS,
                                color: frame.theme.inlay_background,
                            });
                        }
                    }
                    InlayContent::Swatch { color } => {
                        let cell =
                            carets.x(placed.shaped.start + 1) - carets.x(placed.shaped.start);
                        let side = (cell * SWATCH_FILL).min(self.line_height).round();
                        let rect = Rect::new(
                            (x + (cell - side) / 2.0).round(),
                            (y + (self.line_height - side) / 2.0).round(),
                            side,
                            side,
                        );
                        let Rgba([red, green, blue, _]) = Rgba(color.0);
                        let inner = Rect::new(
                            rect.x + SWATCH_BORDER,
                            rect.y + SWATCH_BORDER,
                            rect.width - 2.0 * SWATCH_BORDER,
                            rect.height - 2.0 * SWATCH_BORDER,
                        );
                        let radius = side / 5.0;
                        let boxes = [
                            (rect, radius, frame.theme.separator),
                            (inner, radius - SWATCH_BORDER, Rgba::rgb(red, green, blue)),
                        ];
                        for (rect, radius, color) in boxes {
                            if let Some(rect) =
                                clipped(rect, self.clip).filter(|rect| rect.width > 0.0)
                            {
                                shapes.push(Shape::RoundBox {
                                    rect,
                                    radius: radius.max(0.0),
                                    color,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// The widest drawn row.
    fn widest(&self) -> f32 {
        (0..self.count)
            .filter_map(|n| self.shaped.get(n))
            .map(|line| line.width())
            .fold(0.0, f32::max)
    }

    fn bar(&self, pos: usize) -> Option<Rect> {
        let row = self.row_at(pos)?;
        let x = row.x_caret(pos);
        Some(self.rect(&row, x, x + BAR_WIDTH))
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::path::PathBuf;

    use querion_core::Rope;
    use querion_editor::{Block, BlockSource, Measure, Request};

    use super::*;

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn dashes_sit_on_the_cell_grid_and_are_cut_to_the_range() {
        assert_eq!(strokes(Stroke::Solid, 3.0, 17.0, 8.0), [(3.0, 17.0)]);
        assert_eq!(
            strokes(Stroke::Dashed, 8.0, 24.0, 8.0),
            [(9.0, 15.0), (17.0, 23.0)]
        );
        assert_eq!(
            strokes(Stroke::Dashed, 12.0, 18.0, 8.0),
            [(12.0, 15.0), (17.0, 18.0)]
        );
        assert_eq!(strokes(Stroke::Dashed, 15.0, 17.0, 8.0), []);
        assert_eq!(strokes(Stroke::Dashed, 0.0, 4.0, 0.0), [(0.0, 4.0)]);
        let cell = 8.4;
        let dashes = strokes(Stroke::Dashed, 0.0, 100.0 * cell, cell);
        assert_eq!(dashes.len(), 100);
        for (k, &(a, b)) in dashes.iter().enumerate() {
            let left = k as f32 * cell;
            assert!((a - left - cell / 8.0).abs() < 1e-3, "{k}: {a}");
            assert!((b - a - cell * 0.75).abs() < 1e-3, "{k}: {b}");
        }
    }

    /// Rust nested four deep, every tenth line too long for one row,
    /// some lines ending in CR LF, over many rope chunks.
    fn nested() -> String {
        let mut text = String::from("mod m {\n");
        for n in 0..60 {
            text.push_str("    fn f() {\n        if a {\n            match b {\r\n");
            for k in 0..8 {
                if k == 3 {
                    let _ = writeln!(text, "                call({});", "x, ".repeat(30 + n));
                } else {
                    text.push_str("                call(1, 2);\n");
                }
            }
            text.push_str("            }\n        }\n    }\n");
        }
        text.push_str("}\n");
        text
    }

    fn editor_of(text: &str, wrap: bool, blocks: bool) -> (Editor, ViewId) {
        let mut editor = Editor::with_builtin_commands();
        let empty = editor.focused_view().document();
        let document = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/p/m.rs")));
        editor.open_view(document).expect("a view");
        editor.close_document(empty).expect("closed scratch");
        editor.set_measure(Measure::cells(8.0, 4));
        editor.set_soft_wrap(wrap);
        editor.set_code_blocks(blocks);
        for request in editor.take_requests() {
            if let Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } = request
            {
                let tree = querion_syntax::parse(grammar, &text, old.as_ref()).expect("a tree");
                assert!(editor.parse_result(document, version, tree, None).is_ok());
            }
        }
        let view = editor.focused();
        editor.set_view_size(view, 30, 60).expect("sized");
        editor.set_view_width(view, 480.0).expect("width");
        let virtual_rows = [5, 6, 40, 200]
            .into_iter()
            .map(|line| Block {
                line,
                rows: vec![VirtualRow::default(); 2],
            })
            .collect();
        editor
            .set_blocks(view, BlockSource::Test, virtual_rows)
            .expect("blocks");
        (editor, view)
    }

    #[test]
    fn screens_from_a_line_table_equal_screens_from_the_rope() {
        let text = nested();
        assert!(Rope::from_str(&text).chunks().count() > 10);
        let area = Rect::new(0.0, 0.0, 480.0, 610.0);
        for (wrap, blocks) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut editor, view) = editor_of(&text, wrap, blocks);
            let (mut gaps, mut parts) = (false, false);
            loop {
                let screen = Screen::new(&editor, view, area, 20.0).expect("a screen");
                let layout = editor.view_rows(view).expect("rows");
                let top = layout.clamp(editor.view(view).expect("a view").anchor());
                assert_eq!(
                    screen,
                    Screen::from_layout(&layout, top, area, 20.0),
                    "wrap {wrap}, blocks {blocks}, top {top:?}"
                );
                gaps |= (0..screen.rows.len()).any(|n| screen.gap_above(n));
                parts |= screen
                    .rows
                    .iter()
                    .any(|row| matches!(row, ViewRow::Line { part: 1.., .. }));
                if !editor.scroll_view(view, 7).expect("scrolled") {
                    break;
                }
            }
            assert_eq!(
                (gaps, parts),
                (blocks, wrap),
                "wrap {wrap}, blocks {blocks}"
            );
        }
    }

    #[test]
    fn rows_count_whole_lines_below_the_padding() {
        let area = |height| Rect::new(0.0, 0.0, 100.0, height);
        assert_eq!(EditorPane::rows(area(0.0), 20.0), 0);
        assert_eq!(EditorPane::rows(area(3.0), 20.0), 0);
        assert_eq!(EditorPane::rows(area(23.9), 20.0), 0);
        assert_eq!(EditorPane::rows(area(24.0), 20.0), 1);
        assert_eq!(EditorPane::rows(area(484.0), 20.0), 24);
        assert_eq!(EditorPane::rows(area(500.0), 20.0), 24);
        assert_eq!(EditorPane::rows(area(500.0), 0.0), 0);
        assert_eq!(rows_in(area(500.0), 20.0, f32::ceil), 25);
    }

    #[test]
    fn ranges_reaching_the_screen_include_its_edges_and_spans_across_it() {
        let ranges = [
            Range::new(0, 2),
            Range::new(3, 5),
            Range::new(5, 30),
            Range::new(40, 41),
            Range::new(50, 50),
            Range::new(51, 52),
        ];
        let (skipped, shown) = reaching(&ranges, 5, 50);
        assert_eq!((skipped, shown), (1, &ranges[1..5]));
        let (skipped, shown) = reaching(&ranges, 10, 20);
        assert_eq!((skipped, shown), (2, &ranges[2..3]));
        assert_eq!(reaching(&ranges, 60, 70), (6, &[][..]));
        assert_eq!(reaching(&ranges, 0, 0), (0, &ranges[..1]));
    }
}
