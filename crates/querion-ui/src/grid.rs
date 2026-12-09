use querion_core::RopeSlice;
use querion_editor::database_grid::Grid;
use querion_editor::{Editor, ViewId};
use querion_render::{ColorSpan, Face, Layer, Rect, Rgba, TextRun};

use crate::component::{Frame, push_clipped};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use querion_render::convert;

const PADDING: f32 = 2.0;

/// A row's colors: `NULL` values dim. Their chars are turned into bytes
/// in one pass over the line.
pub(crate) fn colors(
    grid: &Grid,
    row: usize,
    line: RopeSlice<'_>,
    frame: &Frame<'_>,
) -> Vec<ColorSpan> {
    let nulls = grid.nulls(row);
    if nulls.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(nulls.len());
    let mut chars = line.chars();
    let (mut char, mut byte) = (0, 0);
    let mut to = |target: usize| {
        while char < target {
            let Some(c) = chars.next() else {
                break;
            };
            char += 1;
            byte += c.len_utf8();
        }
        byte
    };
    for range in nulls {
        let start = to(range.start);
        let end = to(range.end);
        if start < end {
            out.push(ColorSpan {
                bytes: start..end,
                color: frame.theme.status_inactive_foreground,
                face: Face::Regular,
            });
        }
    }
    out
}

/// The row of column names over a result grid, kept in place as the
/// rows scroll down and moved with them sideways; the primary cursor's
/// column in the foreground, key columns marked.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GridHeader {
    view: ViewId,
    focused: bool,
}

impl GridHeader {
    pub(crate) const fn new(view: ViewId, focused: bool) -> Self {
        Self { view, focused }
    }

    pub(crate) fn height(line_height: f32) -> f32 {
        line_height + 2.0 * PADDING
    }

    /// One line per column: its key mark and name, cut to its width.
    pub(crate) fn lines(self, editor: &Editor, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(grid) = editor.grid_of_view(self.view) else {
            return;
        };
        let icon = Icon::Key.show(frame.options.icons);
        for n in 0..grid.columns().len() {
            let name = grid.header(n).unwrap_or_default();
            if grid.is_key(n) {
                lines.push(n, &format!("{icon} {name}"));
            } else {
                lines.push(n, &name);
            }
        }
    }

    /// Draws the names over `text`, the pane's text area, each where its
    /// cells start in the first drawn row, else where a plain row's
    /// would.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render(
        self,
        editor: &Editor,
        area: Rect,
        text: Rect,
        first_row: Option<(usize, querion_render::ShapedLine<'_>)>,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        push_clipped(&mut layer.under, area, frame.theme.background, area);
        if let Some(tint) = editor.grid_tint(self.view) {
            push_clipped(&mut layer.under, area, Rgba(tint.0), area);
        }
        let rule = Rect::new(area.x, area.y + area.height - 1.0, area.width, 1.0);
        push_clipped(&mut layer.under, rule, frame.theme.separator, area);
        let (Some(grid), Ok(view)) = (editor.grid_of_view(self.view), editor.view(self.view))
        else {
            return;
        };
        if shaped.len() != grid.columns().len() {
            return;
        }
        let current = editor.grid_column(self.view);
        let origin = text.x - view.left();
        let x_of = |column: usize| -> Option<f32> {
            if let Some((row, line)) = &first_row {
                let span = grid.cell_span(*row, column)?;
                Some(line.carets().x(span.start))
            } else {
                let cells: usize = grid.widths()[..column].iter().map(|w| w + 3).sum();
                Some(convert::f32_from_usize(cells) * frame.cell_width)
            }
        };
        let clip = Rect::new(text.x, area.y, text.width, area.height);
        let first = shaped.lines().start;
        for n in 0..grid.columns().len() {
            let Some(x) = x_of(n) else {
                continue;
            };
            let end = x_of(n + 1).map_or(f32::INFINITY, |next| next - 2.0 * frame.cell_width);
            let left = origin + x;
            let right = (origin + end).min(clip.x + clip.width);
            if right <= clip.x || left >= clip.x + clip.width {
                continue;
            }
            let cell = Rect::new(
                left.max(clip.x),
                clip.y,
                right - left.max(clip.x),
                clip.height,
            );
            let color = if self.focused && current == Some(n) {
                frame.theme.foreground
            } else {
                frame.theme.status_inactive_foreground
            };
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (left, area.y + PADDING),
                clip: cell,
                color,
            });
        }
    }
}
