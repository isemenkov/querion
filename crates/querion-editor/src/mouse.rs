//! What the pointer does to views: a click places or adds a cursor, a
//! drag extends the range the press made by grapheme, word or line, the
//! wheel and the scrollbar move a view's top line with its primary
//! cursor kept inside the scroll-off band. Positions come from the UI's
//! hit test; nothing here knows pixels.

use querion_core::{Range, RopeSlice, Selection};

use crate::cursor;
use crate::document::DocumentId;
use crate::editor::{Editor, scroll_off};
use crate::error::EditorError;
use crate::mode::Mode;
use crate::motion::{self, Class};
use crate::rows::{ROW_UNITS, Top, ViewRow, ViewRows};
use crate::view::ViewId;

/// What a press and the drag after it select by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unit {
    /// One click: the cursor of the mode.
    #[default]
    Grapheme,
    /// Two clicks: the word, punctuation or space run.
    Word,
    /// Three clicks or the gutter: the line with its break.
    Line,
}

impl Unit {
    /// The unit of the `count`th click in a row: 1, 2, 3, then 1 again.
    #[must_use]
    pub const fn of_clicks(count: u32) -> Self {
        match count % 3 {
            2 => Self::Word,
            0 => Self::Line,
            _ => Self::Grapheme,
        }
    }
}

/// What a click does to the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClickKind {
    /// One range at the click, the others gone.
    #[default]
    Replace,
    /// The primary range extended to the click.
    Extend,
    /// A range added at the click, made primary.
    Add,
}

/// The press a drag extends from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Drag {
    view: ViewId,
    document: DocumentId,
    version: u64,
    from: From,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    /// The unit range under the press.
    Unit(Range, Unit),
    /// The primary range before a `shift` press.
    Extend(Range),
}

/// The run of the word class under `pos` on its line, `w`'s inner word;
/// `None` on a line break and at the text end.
pub(crate) fn word_at(text: RopeSlice<'_>, pos: usize) -> Option<Range> {
    let (class, _) = motion::step(text, pos, querion_core::Direction::Forward)?;
    if class == Class::Break {
        return None;
    }
    let run = |direction| {
        let mut at = pos;
        while let Some((next, past)) = motion::step(text, at, direction)
            && next == class
        {
            at = past;
        }
        at
    };
    Some(Range::new(
        run(querion_core::Direction::Backward),
        run(querion_core::Direction::Forward),
    ))
}

/// The line of `pos` with its break.
fn line_at(text: RopeSlice<'_>, pos: usize) -> Range {
    let line = cursor::line_of(text, pos);
    let end = if line + 1 < text.len_lines() {
        text.line_to_char(line + 1)
    } else {
        text.len_chars()
    };
    Range::new(cursor::line_start(text, line), end)
}

/// The `unit` under `pos`, forward: the cursor of `mode` for a grapheme,
/// and for a word where there is none.
pub(crate) fn unit_at(text: RopeSlice<'_>, pos: usize, unit: Unit, mode: Mode) -> Range {
    let pos = pos.min(text.len_chars());
    match unit {
        Unit::Grapheme => cursor::place(text, pos, mode),
        Unit::Word => word_at(text, pos).unwrap_or_else(|| cursor::place(text, pos, mode)),
        Unit::Line => line_at(text, pos),
    }
}

/// From the press's unit range to the one under the pointer, both
/// whole: forward with the head past `to` when `to` does not start
/// before `from`, else backward from `from`'s end.
pub(crate) fn span(from: Range, to: Range) -> Range {
    if to.from() >= from.from() {
        Range::new(from.from(), to.to().max(from.to()))
    } else {
        Range::new(from.to(), to.from())
    }
}

/// `range` extended to `pos` as a `shift` click does: from its anchor
/// block in normal and select mode, from its anchor in insert mode.
fn extended(text: RopeSlice<'_>, range: Range, pos: usize, mode: Mode) -> Range {
    let pos = cursor::clamp(text, pos, mode);
    match mode {
        Mode::Insert => Range::new(range.anchor, pos),
        Mode::Normal | Mode::Select => cursor::extend(text, range, pos),
    }
}

/// The primary range replaced by `range` and made primary.
fn with_primary(selection: &Selection, range: Range) -> Selection {
    let mut ranges = selection.ranges().to_vec();
    let at = selection.primary_index();
    ranges[at] = range;
    Selection::new(ranges, at).unwrap_or_else(|_| Selection::single(range.anchor, range.head))
}

/// `range` added and made primary; an equal range already there is made
/// primary instead.
fn with_added(selection: &Selection, range: Range) -> Selection {
    let mut ranges = selection.ranges().to_vec();
    let at = ranges
        .iter()
        .position(|r| r.from() == range.from() && r.to() == range.to())
        .unwrap_or_else(|| {
            ranges.push(range);
            ranges.len() - 1
        });
    Selection::new(ranges, at).unwrap_or_else(|_| selection.clone())
}

/// What a vertical motion keeps per range: grapheme columns, or xs on
/// wrapped rows.
pub(crate) enum Wanted {
    Columns(Vec<usize>),
    Xs(Vec<f32>),
}

impl Wanted {
    /// What each range of `v` wants: what the last vertical motion left,
    /// else where its cursor is now.
    pub(crate) fn of(v: &crate::view::View, layout: &ViewRows<'_>, mode: Mode) -> Self {
        let text = layout.text();
        let at = |range: Range| cursor::clamp(text, cursor::cursor_position(text, range), mode);
        if layout.wraps() {
            return Self::Xs(v.sticky_xs().map_or_else(
                || {
                    v.selection()
                        .iter()
                        .map(|&range| layout.x_of(at(range)).unwrap_or_default())
                        .collect()
                },
                <[f32]>::to_vec,
            ));
        }
        Self::Columns(v.sticky_columns().map_or_else(
            || {
                v.selection()
                    .iter()
                    .map(|&range| cursor::grapheme_column(text, at(range)))
                    .collect()
            },
            <[usize]>::to_vec,
        ))
    }

    /// Where range `index` lands on the row `row` at what it wants;
    /// `from` when `row` is no text row.
    pub(crate) fn pos_on(
        &self,
        layout: &ViewRows<'_>,
        row: Top,
        index: usize,
        from: usize,
        mode: Mode,
    ) -> usize {
        let ViewRow::Line { line, part } = layout.at(row) else {
            return from;
        };
        match self {
            Self::Xs(xs) => {
                let x = xs.get(index).copied().unwrap_or_default();
                layout.pos_at_x(line, part, x).unwrap_or(from)
            }
            Self::Columns(columns) => {
                let text = layout.text();
                let column = columns.get(index).copied().unwrap_or_default();
                let start = cursor::line_start(text, line);
                cursor::lines_to_column(
                    text,
                    start,
                    0,
                    querion_core::Direction::Forward,
                    column,
                    mode,
                )
            }
        }
    }

    /// The wants of the ranges at the indices `order` lists, in its
    /// order.
    pub(crate) fn reordered(&self, order: &[usize]) -> Self {
        match self {
            Self::Columns(columns) => {
                Self::Columns(order.iter().map(|&idx| columns[idx]).collect())
            }
            Self::Xs(xs) => Self::Xs(order.iter().map(|&idx| xs[idx]).collect()),
        }
    }
}

/// Where the primary cursor of `v` lands on the text row `target` at the
/// column or x it wants, with what every range wants; `None` when
/// `target` is no text row.
fn wanted_at(
    v: &crate::view::View,
    layout: &ViewRows<'_>,
    mode: Mode,
    target: Top,
) -> Option<(usize, Wanted)> {
    if !matches!(layout.at(target), ViewRow::Line { .. }) {
        return None;
    }
    let wanted = Wanted::of(v, layout, mode);
    let pos = cursor::cursor_position(layout.text(), v.selection().primary());
    let index = v.selection().primary_index();
    let to = wanted.pos_on(layout, target, index, pos, mode);
    Some((to, wanted))
}

/// The rows a cursor may sit on with `top` the first of `height`, the
/// gaps between rows counted: the scroll-off kept from each edge but at
/// the text's ends.
pub(crate) fn band(layout: &ViewRows<'_>, top: Top, height: usize) -> (Top, Top) {
    if height == 0 {
        return (top, top);
    }
    let off = scroll_off(height);
    let low = if top == layout.first() {
        top
    } else {
        layout.forward(top, off)
    };
    let bottom = layout.forward_units(top, height * ROW_UNITS);
    let high = if bottom == layout.last() {
        bottom
    } else {
        layout.backward(bottom, off)
    };
    (low, high.max(low))
}

/// The first row a view `height` rows tall whose first row is `before`
/// may scroll to on its way to `top`: down not past its last row less the
/// scroll-off, unless `before` is past that already.
pub(crate) fn top_within(layout: &ViewRows<'_>, before: Top, top: Top, height: usize) -> Top {
    let last = layout.last();
    let max_top = if height == 0 {
        last
    } else {
        layout.backward(last, scroll_off(height))
    };
    let top = layout.clamp(top);
    if top > before {
        top.min(max_top.max(before))
    } else {
        top
    }
}

impl Editor {
    /// Whether clicks and drags on views and tabs are refused: a prompt
    /// or picker has the input, or a system paste is awaited.
    pub(crate) fn pointer_refused(&self) -> bool {
        self.prompt().is_some() || self.picker().is_some() || self.waiting_paste().is_some()
    }

    /// A press at `pos` in the view's text: focuses the view and sets
    /// its selection by `unit` and `kind`, keeping the mode. A drag
    /// continues from it until `release`. False and no change while a
    /// prompt, a picker or a paste has the input.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn click(
        &mut self,
        view: ViewId,
        pos: usize,
        unit: Unit,
        kind: ClickKind,
    ) -> Result<bool, EditorError> {
        let document = self.view(view)?.document();
        if self.pointer_refused() {
            return Ok(false);
        }
        self.clear_message();
        self.focus(view)?;
        self.seal_focused();
        self.clear_pending();
        let mode = self.window.mode;
        let doc = &self.documents[&document];
        let version = doc.version();
        let text = doc.text().slice(..);
        let pos = pos.min(text.len_chars());
        let selection = self.views[&view].selection.clone();
        let (range, from) = match kind {
            ClickKind::Extend => {
                let primary = selection.primary();
                (extended(text, primary, pos, mode), From::Extend(primary))
            }
            ClickKind::Replace | ClickKind::Add => {
                let range = unit_at(text, pos, unit, mode);
                (range, From::Unit(range, unit))
            }
        };
        let after = match kind {
            ClickKind::Replace => Selection::single(range.anchor, range.head),
            ClickKind::Extend => with_primary(&selection, range),
            ClickKind::Add => with_added(&selection, range),
        };
        self.set_selection(view, after)?;
        self.window.drag = Some(Drag {
            view,
            document,
            version,
            from,
        });
        Ok(true)
    }

    /// A press on the gutter row of `line`: `click` with the line unit.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn click_line(
        &mut self,
        view: ViewId,
        line: usize,
        kind: ClickKind,
    ) -> Result<bool, EditorError> {
        let document = self.view(view)?.document();
        let text = self.documents[&document].text().slice(..);
        let line = line.min(text.len_lines() - 1);
        let pos = text.line_to_char(line);
        self.click(view, pos, Unit::Line, kind)
    }

    /// The pointer held since a `click` in `view` is over `pos`: the
    /// primary range spans from the press's unit to the unit at `pos`.
    /// False and no change without such a press, after the text changed
    /// or while the input is refused.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn drag(&mut self, view: ViewId, pos: usize) -> Result<bool, EditorError> {
        let document = self.view(view)?.document();
        let Some(drag) = self.window.drag else {
            return Ok(false);
        };
        let doc = &self.documents[&document];
        if drag.view != view
            || drag.document != document
            || drag.version != doc.version()
            || self.pointer_refused()
        {
            return Ok(false);
        }
        let mode = self.window.mode;
        let text = doc.text().slice(..);
        let pos = pos.min(text.len_chars());
        let range = match drag.from {
            From::Unit(from, unit) => span(from, unit_at(text, pos, unit, mode)),
            From::Extend(primary) => extended(text, primary, pos, mode),
        };
        let selection = &self.views[&view].selection;
        if selection.primary() == range {
            return Ok(false);
        }
        let after = with_primary(selection, range);
        self.set_selection(view, after)?;
        Ok(true)
    }

    /// The drag held past the view's top (`lines` < 0) or bottom edge:
    /// extends it `lines` lines on from the primary cursor's line, to
    /// grapheme `column` there, which scrolls the view to follow.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn drag_lines(
        &mut self,
        view: ViewId,
        lines: isize,
        column: usize,
    ) -> Result<bool, EditorError> {
        let v = self.view(view)?;
        let text = self.documents[&v.document()].text().slice(..);
        let line = cursor::line_of(text, cursor::cursor_position(text, v.selection().primary()));
        let last = text.len_lines() - 1;
        let target = line.saturating_add_signed(lines).min(last);
        let start = cursor::line_start(text, target);
        let end = cursor::line_content_end(text, target);
        let mut pos = start;
        for _ in 0..column {
            if pos >= end {
                break;
            }
            pos = querion_core::grapheme::next_grapheme_boundary(text, pos);
        }
        self.drag(view, pos)
    }

    /// Ends the drag and offers what it selected as the primary
    /// selection.
    pub fn release(&mut self) {
        if self.window.drag.take().is_some() {
            self.offer_primary();
        }
    }

    /// Scrolls the view `rows` rows down (up when negative), focus
    /// unchanged; see `scroll_view_to`.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn scroll_view(&mut self, view: ViewId, rows: isize) -> Result<bool, EditorError> {
        let v = self.view(view)?;
        let Some(layout) = self.layout_of(v) else {
            return Ok(false);
        };
        let top = if rows < 0 {
            layout.backward(v.top, rows.unsigned_abs())
        } else {
            layout.forward(v.top, rows.unsigned_abs())
        };
        self.scroll_view_top(view, top)
    }

    /// Scrolls the view `dx` logical pixels right (left when negative),
    /// focus and cursor unchanged; see `scroll_view_x_to`.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn scroll_view_x(&mut self, view: ViewId, dx: f32) -> Result<bool, EditorError> {
        let left = self.view(view)?.left();
        self.scroll_view_x_to(view, left + dx)
    }

    /// Scrolls the view so `left` logical pixels of its text are off its
    /// left edge, focus and cursor unchanged: not below 0, nor past the
    /// widest drawn line and a cell after it at the right edge, unless
    /// the view is past that already; never while its lines wrap. False
    /// when nothing moved.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn scroll_view_x_to(&mut self, view: ViewId, left: f32) -> Result<bool, EditorError> {
        if self.wraps(view) {
            return Ok(false);
        }
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let most = v.measured.max_left().max(v.left);
        let left = if left.is_nan() {
            v.left
        } else {
            left.clamp(0.0, most)
        };
        if left.to_bits() == v.left.to_bits() {
            return Ok(false);
        }
        v.left = left;
        Ok(true)
    }

    /// Makes row `top` the view's first, line `top` while it wraps, as
    /// its scrollbar counts; see `scroll_view_top`.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn scroll_view_to(&mut self, view: ViewId, top: usize) -> Result<bool, EditorError> {
        let v = self.view(view)?;
        let lines = self.documents[&v.document()].text().len_lines();
        let top = if self.wraps(view) {
            Top::line(top.min(lines - 1))
        } else {
            v.rows().top_at(top, lines)
        };
        self.scroll_view_top(view, top)
    }

    /// Makes the row at `top` the view's first, not past its last row
    /// less the scroll-off, focus unchanged. A primary cursor that would
    /// leave the scroll-off band moves to the nearest text row inside it
    /// at its wanted column, or its wanted x while lines wrap; in select
    /// mode its range extends there. With no text row in the band, as
    /// inside a block taller than the view, the cursor stays. Works while
    /// a prompt or a picker is open. False when nothing moved.
    fn scroll_view_top(&mut self, view: ViewId, top: Top) -> Result<bool, EditorError> {
        let v = self.view(view)?;
        let height = v.height();
        let text = self.documents[&v.document()].text().slice(..);
        let Some(layout) = self.layout_of(v) else {
            return Ok(false);
        };
        let before = layout.clamp(v.top);
        let top = top_within(&layout, before, top, height);
        if top == before {
            return Ok(false);
        }
        let mode = self.window.mode;
        let primary = v.selection().primary();
        let pos = cursor::cursor_position(text, primary);
        let row = layout.row_of_pos(pos);
        let (low, high) = band(&layout, top, height);
        let moved = if row < low {
            layout.text_row_from(low, high)
        } else if row > high {
            layout.text_row_until(high, low)
        } else {
            None
        };
        let Some(target) = moved else {
            if let Some(v) = self.views.get_mut(&view) {
                v.top = top;
            }
            return Ok(true);
        };
        let index = v.selection().primary_index();
        let Some((to, sticky)) = wanted_at(v, &layout, mode, target) else {
            return Ok(false);
        };
        let range = match mode {
            Mode::Select => cursor::extend(text, primary, cursor::clamp(text, to, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, to, mode),
        };
        let selection = with_primary(v.selection(), range);
        let count = v.selection().len();
        if self.window.mode == Mode::Insert && view == self.window.focused {
            self.seal_focused();
        }
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        v.top = top;
        let kept = selection.len() == count && selection.primary_index() == index;
        v.selection = selection.clone();
        v.sticky = None;
        v.sticky_x = None;
        if kept {
            match sticky {
                Wanted::Columns(columns) => v.sticky = Some((selection, columns)),
                Wanted::Xs(xs) => v.sticky_x = Some((selection, xs)),
            }
        }
        self.scroll_to_cursor_keeping(view, false);
        Ok(true)
    }

    /// A click on a tab: shows its document in the focused view as `g n`
    /// does. False and no change while the input is refused.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn click_tab(&mut self, document: DocumentId) -> Result<bool, EditorError> {
        self.document(document)?;
        if self.pointer_refused() {
            return Ok(false);
        }
        self.clear_message();
        self.show_document(document)?;
        Ok(true)
    }

    /// A middle click on a tab: closes its document as `:bc` does.
    /// False and no change while the input is refused.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`; `Unsaved` for a modified document, which
    /// stays open.
    pub fn close_tab(&mut self, document: DocumentId) -> Result<bool, EditorError> {
        self.document(document)?;
        if self.pointer_refused() {
            return Ok(false);
        }
        self.clear_message();
        self.close_buffer_by_user(document, false)?;
        Ok(true)
    }

    /// A click on the view's status line: focuses the view. False and no
    /// change while the input is refused.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn click_status(&mut self, view: ViewId) -> Result<bool, EditorError> {
        self.view(view)?;
        if self.pointer_refused() {
            return Ok(false);
        }
        self.clear_message();
        self.focus(view)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;
    use crate::rows::RowMap;

    fn band_of(top: usize, height: usize, last: usize) -> (usize, usize) {
        let rope = Rope::from_str(&"\n".repeat(last));
        let map = RowMap::default();
        let layout = ViewRows::new(&map, rope.slice(..), None);
        let (low, high) = band(&layout, layout.clamp(Top::line(top)), height);
        (low.line, high.line)
    }

    #[test]
    fn the_band_keeps_the_scroll_off_but_reaches_the_ends() {
        assert_eq!(band_of(0, 10, 99), (0, 6));
        assert_eq!(band_of(5, 10, 99), (8, 11));
        assert_eq!(band_of(90, 10, 99), (93, 99));
        assert_eq!(band_of(95, 10, 99), (98, 99));
        assert_eq!(band_of(4, 1, 99), (4, 4));
        assert_eq!(band_of(4, 4, 99), (5, 6));
        assert_eq!(band_of(0, 10, 3), (0, 3));
        assert_eq!(band_of(7, 0, 3), (3, 3));
    }

    #[test]
    fn a_span_keeps_the_press_unit_whole() {
        let press = Range::new(4, 8);
        assert_eq!(span(press, Range::new(10, 12)), Range::new(4, 12));
        assert_eq!(span(press, Range::new(5, 6)), Range::new(4, 8));
        assert_eq!(span(press, Range::new(0, 2)), Range::new(8, 0));
        assert_eq!(span(Range::point(3), Range::point(1)), Range::new(3, 1));
        assert_eq!(span(Range::point(3), Range::point(3)), Range::point(3));
    }

    #[test]
    fn units_follow_the_mode() {
        let rope = Rope::from_str("ab, cd\nef");
        let text = rope.slice(..);
        assert_eq!(
            unit_at(text, 1, Unit::Grapheme, Mode::Normal),
            Range::new(1, 2)
        );
        assert_eq!(
            unit_at(text, 6, Unit::Grapheme, Mode::Normal),
            Range::new(5, 6)
        );
        assert_eq!(
            unit_at(text, 6, Unit::Grapheme, Mode::Insert),
            Range::point(6)
        );
        assert_eq!(unit_at(text, 0, Unit::Word, Mode::Normal), Range::new(0, 2));
        assert_eq!(unit_at(text, 2, Unit::Word, Mode::Normal), Range::new(2, 3));
        assert_eq!(unit_at(text, 6, Unit::Word, Mode::Insert), Range::point(6));
        assert_eq!(
            unit_at(text, 99, Unit::Word, Mode::Normal),
            Range::new(8, 9)
        );
        assert_eq!(unit_at(text, 3, Unit::Line, Mode::Normal), Range::new(0, 7));
        assert_eq!(unit_at(text, 8, Unit::Line, Mode::Insert), Range::new(7, 9));
    }

    #[test]
    fn an_added_range_becomes_primary_once() {
        let selection = Selection::new(vec![Range::new(0, 1), Range::new(5, 6)], 1)
            .unwrap_or_else(|err| panic!("{err}"));
        let added = with_added(&selection, Range::new(3, 4));
        assert_eq!(added.ranges().len(), 3);
        assert_eq!(added.primary(), Range::new(3, 4));
        let again = with_added(&added, Range::new(0, 1));
        assert_eq!(again.ranges().len(), 3);
        assert_eq!(again.primary(), Range::new(0, 1));
        let merged = with_added(&selection, Range::new(0, 3));
        assert_eq!(merged.ranges(), [Range::new(0, 3), Range::new(5, 6)]);
        assert_eq!(merged.primary(), Range::new(0, 3));
    }
}
