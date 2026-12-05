use std::fmt::Write;
use std::ops::Range;

use querion_core::RopeSlice;
use querion_editor::{
    Diagnostic, Editor, Mode, RowMap, Severity, ViewId, ViewRow, cursor_position,
};
use querion_render::{Layer, Rect, TextRun};

use crate::component::{Component, Frame, LineNumbers, Size, is_empty, push_clipped};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::pane::{Screen, document_of};

/// Left of the sign cell.
const PADDING: f32 = 8.0;

/// The fewest cells the number column takes.
const MIN_NUMBER_CELLS: usize = 3;

/// What the sign cell of a line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sign {
    Diagnostic(Severity),
    Mark(char),
}

/// Left of a view's text on `gutter-background`: 8 px, the sign cell,
/// one cell of gap, the line numbers right aligned and one cell of gap
/// (neither with numbers off). The sign cell shows the severity's icon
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

    /// The gutter's width for a text of `lines` lines: its last cell
    /// is the gap before the text.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn width(lines: usize, numbers: LineNumbers, cell_width: f32) -> f32 {
        let cells = Self::number_cells(lines, numbers);
        let numbers = if cells == 0 { 0 } else { cells + 1 };
        PADDING + cell_width * (numbers + 1) as f32 + Self::gap(cell_width)
    }

    /// The gap between the numbers and the text, the gutter's last cell.
    const fn gap(cell_width: f32) -> f32 {
        cell_width
    }

    /// The view's gutter gap, at most the gutter's width.
    pub(crate) fn gap_for(editor: &Editor, view: ViewId, frame: &Frame<'_>) -> f32 {
        Self::gap(frame.cell_width).min(Self::width_for(editor, view, frame))
    }

    /// The x of the number column from the gutter's left edge.
    fn numbers_x(cell_width: f32) -> f32 {
        PADDING + 2.0 * cell_width
    }

    /// The gutter's width for the view's document.
    pub(crate) fn width_for(editor: &Editor, view: ViewId, frame: &Frame<'_>) -> f32 {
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
}

/// The drawn lines that get a number, on their first row, in row order.
fn numbered(screen: &Screen) -> impl Iterator<Item = usize> + '_ {
    screen.rows.iter().filter_map(|row| match *row {
        ViewRow::Line { line, part: 0 } => Some(line),
        ViewRow::Line { .. } | ViewRow::Virtual { .. } => None,
    })
}

/// The view's line numbers: a result grid's are its row numbers,
/// whatever the setting.
fn numbers_of(editor: &Editor, view: ViewId, frame: &Frame<'_>) -> LineNumbers {
    if editor.grid_of_view(view).is_some() {
        LineNumbers::Absolute
    } else {
        frame.options.line_numbers
    }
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
        if is_empty(area) {
            return;
        }
        let Some((primary, _, relative)) = self.layout(editor, frame) else {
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
        let Some((primary, _, _)) = self.layout(editor, frame) else {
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
        let first = shaped.lines().start;
        let signs = self.signs(editor, shown.clone());
        let numbered: Vec<usize> = numbered(screen).collect();
        let numbers = shaped.len().saturating_sub(signs.len()).min(numbered.len());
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
    fn the_gutter_spaces_signs_and_numbers() {
        let width = |lines, numbers| Gutter::width(lines, numbers, 10.0);
        assert!((width(10, LineNumbers::Absolute) - 68.0).abs() < f32::EPSILON);
        assert!((width(1000, LineNumbers::Relative) - 78.0).abs() < f32::EPSILON);
        assert!((width(1000, LineNumbers::Off) - 28.0).abs() < f32::EPSILON);
        assert!((Gutter::numbers_x(10.0) - 28.0).abs() < f32::EPSILON);
    }
}
