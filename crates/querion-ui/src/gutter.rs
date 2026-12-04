use std::fmt::Write;
use std::ops::Range;

use querion_core::RopeSlice;
use querion_editor::{
    Diagnostic, DiffMark, Editor, Hunk, LogView, Mode, Role, RowMap, Severity, Stage, Top, ViewId,
    ViewRow, conflicts_in, cursor_position,
};
use querion_render::{Layer, Quad, Rect, Rgba, TextRun};

use crate::component::{Component, Frame, LineNumbers, Size, is_empty, push_clipped};
use crate::graph;
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::pane::EditorPane;
use crate::pane::{Screen, document_of};

/// Left of the sign cell.
const PADDING: f32 = 8.0;

/// The fewest cells the number column takes.
const MIN_NUMBER_CELLS: usize = 3;

/// The diff column after the numbers.
const DIFF_WIDTH: f32 = 4.0;
/// A mark's width in the diff column.
const BAR: f32 = 3.0;
/// A deletion's mark's height, centred on its line boundary.
const DELETED: f32 = 8.0;

/// What the sign cell of a line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sign {
    Diagnostic(Severity),
    Mark(char),
}

/// Left of a view's text on `gutter-background`: 8 px, the sign cell,
/// one cell of gap, the line numbers right aligned and one cell of gap
/// (neither with numbers off), a 4 px diff column, one cell of gap; for
/// the git log, its graph instead. The diff column marks the lines of
/// each hunk, or the boundary of a deletion, in the color of its kind:
/// filled when unstaged, half transparent when partly staged, outlined
/// when staged; a merge conflict's lines in `conflict`
/// over them. The sign cell shows the severity's icon
/// (`●` with icons off) in the color of the most severe diagnostic
/// starting on the line, else the letter of a mark
/// whose primary cursor is on it. Focused, the primary cursor's line has
/// the current line under it and its number in `line-number-current`.
#[derive(Debug, Clone, Copy)]
pub struct Gutter {
    view: ViewId,
    focused: bool,
}

impl Gutter {
    #[must_use]
    pub const fn new(view: ViewId, focused: bool) -> Self {
        Self { view, focused }
    }

    /// The cells of the number column for a text of `lines` lines: as many
    /// as its digits, at least three; none with numbers off.
    #[must_use]
    pub fn number_cells(lines: usize, numbers: LineNumbers) -> usize {
        match numbers {
            LineNumbers::Off => 0,
            LineNumbers::Absolute | LineNumbers::Relative => {
                let digits = lines.max(1).ilog10() as usize + 1;
                digits.max(MIN_NUMBER_CELLS)
            }
        }
    }

    /// The gutter's width for a text of `lines` lines, with the diff
    /// column when `diff`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn width(lines: usize, numbers: LineNumbers, cell_width: f32) -> f32 {
        Self::diff_x(Self::number_cells(lines, numbers), cell_width)
            + DIFF_WIDTH
            + Self::gap(cell_width)
    }

    /// The gap between the diff column and the text, the gutter's last
    /// cell.
    const fn gap(cell_width: f32) -> f32 {
        cell_width
    }

    /// The view's gutter gap, at most the gutter's width; none in the
    /// git log, whose gutter is the graph.
    pub(crate) fn gap_for(editor: &Editor, view: ViewId, frame: &Frame<'_>) -> f32 {
        if log_of(editor, view).is_some() {
            return 0.0;
        }
        Self::gap(frame.cell_width).min(Self::width_for(editor, view, frame))
    }

    /// The x of the number column from the gutter's left edge.
    fn numbers_x(cell_width: f32) -> f32 {
        PADDING + 2.0 * cell_width
    }

    /// The x of the diff column from the gutter's left edge, after
    /// `cells` number cells.
    #[allow(clippy::cast_precision_loss)]
    fn diff_x(cells: usize, cell_width: f32) -> f32 {
        let numbers = if cells == 0 { 0 } else { cells + 1 };
        PADDING + cell_width * (numbers + 2) as f32
    }

    /// The gutter's width for the view's document.
    pub(crate) fn width_for(editor: &Editor, view: ViewId, frame: &Frame<'_>) -> f32 {
        if let Some(log) = log_of(editor, view) {
            return graph::width(log.lanes());
        }
        let lines = document_of(editor, view).map_or(1, |doc| doc.text().len_lines());
        Self::width(lines, numbers_of(editor, view, frame), frame.cell_width)
    }

    /// The cells of the view's number column.
    fn cells(self, editor: &Editor, frame: &Frame<'_>) -> usize {
        document_of(editor, self.view).map_or(0, |doc| {
            Self::number_cells(doc.text().len_lines(), numbers_of(editor, self.view, frame))
        })
    }

    /// Whether the numbers are distances to the primary cursor's line:
    /// relative numbers outside insert mode, or in a pane without focus.
    fn relative(self, editor: &Editor, frame: &Frame<'_>) -> bool {
        numbers_of(editor, self.view, frame) == LineNumbers::Relative
            && (!self.focused || editor.mode() != Mode::Insert)
    }

    /// The primary cursor's line, the view's rows and whether numbers
    /// are relative.
    fn layout<'a>(
        self,
        editor: &'a Editor,
        frame: &Frame<'_>,
    ) -> Option<(usize, &'a RowMap, bool)> {
        let view = editor.view(self.view).ok()?;
        let text = document_of(editor, self.view)?.text().slice(..);
        let primary = text.char_to_line(cursor_position(text, view.selection().primary()));
        Some((primary, view.rows(), self.relative(editor, frame)))
    }

    fn signs(self, editor: &Editor, lines: Range<usize>) -> Vec<(usize, Sign)> {
        let Some(document) = document_of(editor, self.view) else {
            return Vec::new();
        };
        let text = document.text().slice(..);
        let id = editor.view(self.view).map(querion_editor::View::document);
        let marks = id.map_or_else(|_| Vec::new(), |id| editor.marks_on(id, lines.clone()));
        merge(&signs(text, document.diagnostics(), lines), &marks)
    }

    /// The drawn old rows that get a `-`: none without the number
    /// column.
    fn dashes(
        self,
        editor: &Editor,
        frame: &Frame<'_>,
        (map, screen): (&RowMap, &Screen),
    ) -> Vec<(usize, usize)> {
        if self.cells(editor, frame) > 0 {
            old_rows(map, screen)
        } else {
            Vec::new()
        }
    }

    /// The marks of the git changes on the drawn lines in the diff
    /// column at `x`: a sign for each hunk against `HEAD`, and with the
    /// inline changes shown a deleted mark at the old rows of each hunk
    /// against the view's base, in place of the sign of a deletion there.
    fn diff_marks(
        self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        (map, screen): (&RowMap, &Screen),
        x: f32,
        quads: &mut Vec<Quad>,
    ) {
        let Some(changes) = document_of(editor, self.view).and_then(|doc| doc.git_changes()) else {
            return;
        };
        let base = editor
            .view(self.view)
            .ok()
            .and_then(querion_editor::View::changes_base);
        let shown = screen.lines();
        let old: &[Hunk] = base.map_or(&[], |base| changes.shown_in(base, shown.clone()));
        let old: Vec<&Hunk> = old.iter().filter(|hunk| !hunk.base.is_empty()).collect();
        for hunk in &old {
            let rect = old_mark(hunk, map, screen, x);
            sign(rect, frame.theme.diff_deleted, hunk.stage, area, quads);
        }
        for hunk in changes.hunks_in(shown) {
            let replaced = hunk.current.is_empty()
                && old
                    .iter()
                    .any(|old| old.current.start == hunk.current.start);
            if !replaced {
                let rect = mark(hunk, map, screen, x);
                sign(rect, frame.theme.diff(hunk.kind), hunk.stage, area, quads);
            }
        }
    }

    /// A bar in `conflict` over each merge conflict on the drawn lines in
    /// the diff column at `x`, over the hunks' marks there.
    #[allow(clippy::cast_precision_loss)]
    fn conflict_marks(
        self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        (map, screen): (&RowMap, &Screen),
        x: f32,
        quads: &mut Vec<Quad>,
    ) {
        let Ok(document) = editor.view(self.view).map(querion_editor::View::document) else {
            return;
        };
        let y = |at: Top| screen.y(screen.index(at));
        for conflict in conflicts_in(editor.git_conflicts(document), screen.lines()) {
            let from = y(first_row(map, screen, conflict.whole.start));
            let to = screen.bottom_above(screen.index(Top::line(conflict.whole.end)));
            let rect = Rect::new(x, from, BAR, to - from);
            push_clipped(quads, rect, frame.theme.conflict, area);
        }
    }
}

/// A diff mark in `color`: filled when unstaged, half transparent when
/// partly staged, outlined when staged.
fn sign(rect: Rect, color: Rgba, stage: Stage, area: Rect, quads: &mut Vec<Quad>) {
    match stage {
        Stage::Unstaged => push_clipped(quads, rect, color, area),
        Stage::Partly => push_clipped(quads, rect, half(color), area),
        Stage::Staged => {
            for edge in outline(rect) {
                push_clipped(quads, edge, color, area);
            }
        }
    }
}

/// Where the mark of the old rows of `hunk` sits with the changes shown:
/// over the last rows of the block above its first current line, as many
/// as its lines at `HEAD`.
fn old_mark(hunk: &Hunk, map: &RowMap, screen: &Screen, x: f32) -> Rect {
    let line = screen.index(first_row(map, screen, hunk.current.start));
    let base = isize::try_from(hunk.base.len()).unwrap_or(isize::MAX);
    let first = line
        .saturating_sub(base)
        .max(screen.index(Top::line(hunk.current.start)));
    let top = screen.y(first);
    Rect::new(x, top, BAR, screen.bottom_above(line) - top)
}

/// The first text row of `line`, after its block.
fn first_row(map: &RowMap, screen: &Screen, line: usize) -> Top {
    Top {
        line,
        skip: map.block_len(line, screen.lines),
    }
}

/// The drawn rows showing lines at `HEAD` of the inline changes.
fn old_rows(map: &RowMap, screen: &Screen) -> Vec<(usize, usize)> {
    (0..screen.rows.len())
        .filter_map(|n| {
            let row = screen.virtual_row(map, n)?;
            let old = matches!(
                row.background,
                Some(Role::Diff {
                    mark: DiffMark::Old,
                    ..
                })
            );
            match screen.rows[n] {
                ViewRow::Virtual { line, .. } if old => Some((n, line)),
                ViewRow::Virtual { .. } | ViewRow::Line { .. } => None,
            }
        })
        .collect()
}

/// Where the mark of `hunk` sits in the diff column at `x` of the drawn
/// rows: over its lines and the blocks between them, or for a deletion
/// across the boundary it sits on, above the block there.
fn mark(hunk: &Hunk, map: &RowMap, screen: &Screen, x: f32) -> Rect {
    let y = |at: Top| screen.y(screen.index(at));
    let end = screen.bottom_above(screen.index(Top::line(hunk.current.end)));
    if hunk.current.is_empty() {
        Rect::new(x, end - DELETED / 2.0, BAR, DELETED)
    } else {
        let from = y(first_row(map, screen, hunk.current.start));
        Rect::new(x, from, BAR, end - from)
    }
}

/// The four 1 px edges of `rect`.
fn outline(rect: Rect) -> [Rect; 4] {
    let inner = (rect.height - 2.0).max(0.0);
    [
        Rect::new(rect.x, rect.y, rect.width, 1.0),
        Rect::new(rect.x, rect.y + rect.height - 1.0, rect.width, 1.0),
        Rect::new(rect.x, rect.y + 1.0, 1.0, inner),
        Rect::new(rect.x + rect.width - 1.0, rect.y + 1.0, 1.0, inner),
    ]
}

const fn half(Rgba([r, g, b, a]): Rgba) -> Rgba {
    Rgba([r, g, b, a / 2])
}

/// The drawn lines that get a number, on their first row, in row order.
fn numbered(screen: &Screen) -> impl Iterator<Item = usize> + '_ {
    screen.rows.iter().filter_map(|row| match *row {
        ViewRow::Line { line, part: 0 } => Some(line),
        ViewRow::Line { .. } | ViewRow::Virtual { .. } => None,
    })
}

/// The git log when the view shows it.
/// The view's line numbers: a result grid's are its row numbers,
/// whatever the setting.
fn numbers_of(editor: &Editor, view: ViewId, frame: &Frame<'_>) -> LineNumbers {
    if editor.grid_of_view(view).is_some() {
        LineNumbers::Absolute
    } else {
        frame.options.line_numbers
    }
}

pub(crate) fn log_of(editor: &Editor, view: ViewId) -> Option<LogView<'_>> {
    let document = editor.view(view).ok()?.document();
    editor.git_log_view(document)
}

/// What the line shows in the number column: its 1-based number, or
/// with `relative` its distance to `primary`, which shows its own.
pub(crate) const fn number(line: usize, primary: usize, relative: bool) -> usize {
    if relative && line != primary {
        line.abs_diff(primary)
    } else {
        line + 1
    }
}

/// Diagnostic signs over mark signs, one per line, in line order.
pub(crate) fn merge(
    diagnostics: &[(usize, Severity)],
    marks: &[(usize, char)],
) -> Vec<(usize, Sign)> {
    let mut out: Vec<(usize, Sign)> = diagnostics
        .iter()
        .map(|&(line, severity)| (line, Sign::Diagnostic(severity)))
        .chain(
            marks
                .iter()
                .filter(|(line, _)| diagnostics.binary_search_by_key(line, |d| d.0).is_err())
                .map(|&(line, name)| (line, Sign::Mark(name))),
        )
        .collect();
    out.sort_by_key(|&(line, _)| line);
    out
}

/// The lines of `lines` where a diagnostic starts, each with the most
/// severe one starting there, in line order.
pub(crate) fn signs(
    text: RopeSlice<'_>,
    diagnostics: &[Diagnostic],
    lines: Range<usize>,
) -> Vec<(usize, Severity)> {
    let lines = lines.start..lines.end.min(text.len_lines());
    if lines.is_empty() {
        return Vec::new();
    }
    let from = text.line_to_char(lines.start);
    let to = if lines.end < text.len_lines() {
        text.line_to_char(lines.end)
    } else {
        text.len_chars() + 1
    };
    let first = diagnostics.partition_point(|item| item.start < from);
    let mut out: Vec<(usize, Severity)> = Vec::new();
    for item in diagnostics[first..]
        .iter()
        .take_while(|item| item.start < to)
    {
        let line = text.char_to_line(item.start);
        match out.last_mut() {
            Some((last, severity)) if *last == line => *severity = (*severity).min(item.severity),
            _ => out.push((line, item.severity)),
        }
    }
    out
}

impl Component for Gutter {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Fill
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        if let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) {
            self.lines_in(editor, &screen, area, frame, lines);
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
}

impl Gutter {
    /// Pushes the gutter's lines for `screen`, the view's rows in `area`.
    pub(crate) fn lines_in(
        self,
        editor: &Editor,
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        lines: &mut Lines,
    ) {
        if is_empty(area) || log_of(editor, self.view).is_some() {
            return;
        }
        let Some((primary, map, relative)) = self.layout(editor, frame) else {
            return;
        };
        let shown = screen.lines();
        let cells = self.cells(editor, frame);
        let no_rows = editor
            .grid_of_view(self.view)
            .is_some_and(querion_editor::database_grid::Grid::is_empty);
        if cells > 0 && !no_rows {
            let mut label = String::new();
            for line in numbered(screen) {
                label.clear();
                let _ = write!(label, "{:>cells$}", number(line, primary, relative));
                lines.push(line, &label);
            }
        }
        for (line, sign) in self.signs(editor, shown) {
            match sign {
                Sign::Diagnostic(severity) => {
                    lines.push(line, Icon::for_severity(severity).show(frame.options.icons));
                }
                Sign::Mark(name) => lines.push(line, name.encode_utf8(&mut [0; 4])),
            }
        }
        let dash = format!("{:>cells$}", "-");
        for (_, line) in self.dashes(editor, frame, (map, screen)) {
            lines.push(line, &dash);
        }
    }

    /// Draws the gutter of `screen`, the view's rows in `area`.
    pub(crate) fn render_in(
        self,
        editor: &Editor,
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        if is_empty(area) {
            return;
        }
        let Some((primary, map, _)) = self.layout(editor, frame) else {
            return;
        };
        let shown = screen.lines();
        let y_n = |n: usize| screen.y(n.cast_signed());
        let y = |line: usize| screen.n_of(line).map(y_n);
        push_clipped(&mut layer.under, area, frame.theme.gutter_background, area);
        if self.focused {
            for (n, _) in screen.rows_of(primary) {
                let rect = Rect::new(area.x, y_n(n), area.width, frame.line_height);
                push_clipped(&mut layer.under, rect, frame.theme.current_line, area);
            }
        }
        if let Some(log) = log_of(editor, self.view) {
            let highlight = editor.git_log_highlight(self.view);
            let whole = EditorPane::rows(area, frame.line_height).min(shown.len());
            graph::draw(
                log,
                highlight.as_deref(),
                shown.start..shown.start + whole,
                area.x,
                y_n(0),
                frame.line_height,
                frame.theme,
                &mut layer.shapes,
            );
            return;
        }
        let column = area.x + Self::diff_x(self.cells(editor, frame), frame.cell_width);
        self.diff_marks(editor, area, frame, (map, screen), column, &mut layer.under);
        self.conflict_marks(editor, area, frame, (map, screen), column, &mut layer.under);
        let first = shaped.lines().start;
        let signs = self.signs(editor, shown.clone());
        let numbered: Vec<usize> = numbered(screen).collect();
        let dashes = self.dashes(editor, frame, (map, screen));
        let numbers = shaped
            .len()
            .saturating_sub(signs.len() + dashes.len())
            .min(numbered.len());
        let theme = frame.theme;
        let x = area.x + Self::numbers_x(frame.cell_width);
        let mut k = 0;
        while k < numbers {
            let line = numbered[k];
            let current = self.focused && line == primary;
            let n = screen.n_of(line).unwrap_or_default();
            let mut end = k + 1;
            while end < numbers
                && !current
                && !(self.focused && numbered[end] == primary)
                && screen.n_of(numbered[end]) == Some(n + end - k)
                && !screen.gap_above(n + end - k)
            {
                end += 1;
            }
            let color = if current {
                theme.line_number_current
            } else {
                theme.line_number
            };
            layer.text.push(TextRun {
                origin: (x, y_n(n)),
                lines: first + k..first + end,
                clip: area,
                color,
            });
            k = end;
        }
        let signs_len = signs.len();
        for (n, (line, sign)) in signs.into_iter().enumerate() {
            let at = first + numbers + n;
            if at >= shaped.lines().end {
                break;
            }
            let Some(sign_y) = y(line) else {
                continue;
            };
            let color = match sign {
                Sign::Diagnostic(severity) => theme.severity(severity),
                Sign::Mark(_) => theme.mark,
            };
            layer.text.push(TextRun {
                lines: at..at + 1,
                origin: (area.x + PADDING, sign_y),
                clip: area,
                color,
            });
        }
        let from = first + numbers + signs_len;
        dashes_at(
            &dashes,
            from..shaped.lines().end,
            (x, &y_n),
            area,
            frame,
            layer,
        );
    }
}

/// The `-` of each old row in `dashes`, shaped as `lines`, at `x` and
/// the top `y` gives each drawn row.
fn dashes_at(
    dashes: &[(usize, usize)],
    lines: Range<usize>,
    (x, y): (f32, &dyn Fn(usize) -> f32),
    area: Rect,
    frame: &Frame<'_>,
    layer: &mut Layer,
) {
    for (at, &(n, _)) in lines.zip(dashes) {
        layer.text.push(TextRun {
            lines: at..at + 1,
            origin: (x, y(n)),
            clip: area,
            color: frame.theme.diff_deleted,
        });
    }
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    fn item(start: usize, severity: Severity) -> Diagnostic {
        Diagnostic {
            start,
            end: start + 1,
            severity,
            message: String::new(),
            source: None,
            code: None,
            docs: None,
            server: 0,
        }
    }

    #[test]
    fn the_most_severe_start_per_line() {
        let rope = Rope::from_str("ab\ncd\nef\ngh");
        let items = [
            item(0, Severity::Hint),
            item(1, Severity::Warning),
            item(4, Severity::Info),
            item(6, Severity::Hint),
            item(7, Severity::Error),
            item(11, Severity::Warning),
        ];
        let text = rope.slice(..);
        assert_eq!(
            signs(text, &items, 0..4),
            [
                (0, Severity::Warning),
                (1, Severity::Info),
                (2, Severity::Error),
                (3, Severity::Warning)
            ]
        );
        assert_eq!(signs(text, &items, 1..2), [(1, Severity::Info)]);
        assert_eq!(signs(text, &items, 3..9), [(3, Severity::Warning)]);
        assert_eq!(signs(text, &items, 4..9), []);
        assert_eq!(signs(text, &[], 0..4), []);
    }

    #[test]
    fn a_mark_under_a_diagnostic_is_hidden() {
        let diagnostics = [(1, Severity::Error), (4, Severity::Hint)];
        let marks = [(0, 'a'), (1, 'b'), (3, 'C'), (4, 'd')];
        assert_eq!(
            merge(&diagnostics, &marks),
            [
                (0, Sign::Mark('a')),
                (1, Sign::Diagnostic(Severity::Error)),
                (3, Sign::Mark('C')),
                (4, Sign::Diagnostic(Severity::Hint)),
            ]
        );
        assert_eq!(merge(&[], &[]), []);
    }

    #[test]
    fn relative_numbers_count_from_the_primary_line() {
        assert_eq!(number(0, 0, false), 1);
        assert_eq!(number(9, 0, false), 10);
        assert_eq!(number(4, 4, true), 5);
        assert_eq!(number(0, 4, true), 4);
        assert_eq!(number(9, 4, true), 5);
        assert_eq!(number(5, 4, true), 1);
        assert_eq!(number(0, 0, true), 1);
        assert_eq!(number(99, 0, true), 99);
    }

    #[test]
    fn the_number_column_fits_the_line_count() {
        let cells = |lines| Gutter::number_cells(lines, LineNumbers::Absolute);
        assert_eq!(
            [0, 1, 9, 99, 999, 1000, 99_999, 100_000].map(cells),
            [3, 3, 3, 3, 3, 4, 5, 6]
        );
        assert_eq!(Gutter::number_cells(1000, LineNumbers::Relative), 4);
        assert_eq!(Gutter::number_cells(1000, LineNumbers::Off), 0);
    }

    #[test]
    fn the_gutter_spaces_signs_numbers_and_diff_column() {
        let width = |lines, numbers| Gutter::width(lines, numbers, 10.0);
        assert!((width(10, LineNumbers::Absolute) - 82.0).abs() < f32::EPSILON);
        assert!((width(1000, LineNumbers::Relative) - 92.0).abs() < f32::EPSILON);
        assert!((width(1000, LineNumbers::Off) - 42.0).abs() < f32::EPSILON);
        assert!((Gutter::numbers_x(10.0) - 28.0).abs() < f32::EPSILON);
        assert!((Gutter::diff_x(3, 10.0) - 68.0).abs() < f32::EPSILON);
        assert!((Gutter::diff_x(4, 10.0) - 78.0).abs() < f32::EPSILON);
        assert!((Gutter::diff_x(0, 10.0) - 28.0).abs() < f32::EPSILON);
    }
}
