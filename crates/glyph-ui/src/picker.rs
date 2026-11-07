use glyph_core::RopeSlice;
use glyph_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use glyph_editor::{CommandEntry, Editor, Items, Target};
use glyph_render::{ColorSpan, Layer, Rect, TextRun, TextSystem};

use crate::component::{Component, Frame, Size, clipped, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 4.0);
const BAR_WIDTH: f32 = 2.0;
const PROMPT: &str = "> ";
const WIDTH_SHARE: f32 = 0.9;
const MAX_CELLS: f32 = 120.0;
const HEIGHT_SHARE: f32 = 0.7;
const NAME_CELLS: usize = 32;
const KEYS_CELLS: usize = 24;
const GAP: &str = "  ";

/// The open picker in a box centered over the panes: the query after
/// `> ` with a bar caret and `<matched>/<total>` on the right, `…` after
/// it while the list may still change, then the rows, the selected one on
/// the selection color and matched chars in `picker-match`. A label
/// wider than its row is cut from the left after a `…`. A command row is
/// a name column as wide as the longest name (at most `NAME_CELLS`), a
/// keys column as wide as the longest keys (at most `KEYS_CELLS`) and the
/// doc in what is left, cells too wide for their column cut at the right
/// with `…`; keys and doc in the status text color.
#[derive(Debug, Default, Clone, Copy)]
pub struct Picker;

impl Picker {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// The box inside the fill area.
    fn frame_box(area: Rect, frame: &Frame<'_>) -> Rect {
        let width = (area.width * WIDTH_SHARE).min(MAX_CELLS * frame.cell_width);
        let height = area.height * HEIGHT_SHARE;
        Rect::new(
            area.x + (area.width - width) / 2.0,
            area.y + (area.height - height) / 2.0,
            width,
            height,
        )
    }

    /// Whole rows that fit under the input row.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn rows(frame_box: Rect, line_height: f32) -> usize {
        if line_height <= 0.0 {
            return 0;
        }
        ((frame_box.height - 2.0 * PADDING.1 - line_height) / line_height)
            .floor()
            .max(0.0) as usize
    }

    /// The cells a row has room for.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn room(frame_box: Rect, frame: &Frame<'_>) -> usize {
        if frame.cell_width > 0.0 {
            ((frame_box.width - 2.0 * PADDING.0) / frame.cell_width)
                .floor()
                .max(1.0) as usize
        } else {
            usize::MAX
        }
    }

    /// The name and keys column widths of the command items.
    fn columns(items: &Items) -> (usize, usize) {
        let (name, keys) = items
            .iter()
            .filter_map(|item| match &item.target {
                Target::Command(entry) => {
                    Some((item.label.chars().count(), entry.keys.chars().count()))
                }
                Target::Path(_)
                | Target::Document(_)
                | Target::Spot(_)
                | Target::Project(_)
                | Target::Action { .. } => None,
            })
            .fold((0, 0), |(name, keys), (n, k)| (name.max(n), keys.max(k)));
        (name.min(NAME_CELLS), keys.min(KEYS_CELLS))
    }

    /// The row's label as drawn and the spans of its matched chars.
    fn label(
        label: &str,
        indices: &[u32],
        room: usize,
        frame: &Frame<'_>,
    ) -> (String, Vec<ColorSpan>) {
        let len = label.chars().count();
        let (shown, cut) = if len > room {
            let cut = snap_to_grapheme_next(RopeSlice::from(label), len - (room - 1));
            let rest: String = label.chars().skip(cut).collect();
            (format!("…{rest}"), Some(cut))
        } else {
            (label.to_owned(), None)
        };
        let wanted: Vec<usize> = indices
            .iter()
            .filter_map(|&index| {
                let index = index as usize;
                match cut {
                    Some(cut) => index.checked_sub(cut).map(|n| n + 1),
                    None => Some(index),
                }
            })
            .collect();
        let spans = shown
            .char_indices()
            .enumerate()
            .filter(|(n, _)| wanted.binary_search(n).is_ok())
            .map(|(_, (byte, c))| ColorSpan {
                bytes: byte..byte + c.len_utf8(),
                color: frame.theme.picker_match,
            })
            .collect();
        (shown, spans)
    }

    /// A command row: name, keys and doc in their columns, trailing
    /// spaces cut.
    fn command_row(
        label: &str,
        entry: &CommandEntry,
        indices: &[u32],
        (name_cells, keys_cells): (usize, usize),
        room: usize,
        frame: &Frame<'_>,
    ) -> (String, Vec<ColorSpan>) {
        let (name, kept) = cut_right(label, name_cells);
        let mut spans: Vec<ColorSpan> = name
            .char_indices()
            .enumerate()
            .filter(|(n, _)| {
                *n < kept && u32::try_from(*n).is_ok_and(|n| indices.binary_search(&n).is_ok())
            })
            .map(|(_, (byte, c))| ColorSpan {
                bytes: byte..byte + c.len_utf8(),
                color: frame.theme.picker_match,
            })
            .collect();
        let mut row = pad(name, name_cells);
        row.push_str(GAP);
        let rest = row.len();
        row.push_str(&pad(cut_right(&entry.keys, keys_cells).0, keys_cells));
        row.push_str(GAP);
        let used = name_cells + keys_cells + 2 * GAP.len();
        if let Some(doc_cells) = room.checked_sub(used).filter(|&cells| cells > 0) {
            row.push_str(&cut_right(entry.doc, doc_cells).0);
        }
        row.truncate(row.trim_end().len());
        if row.len() > rest {
            spans.push(ColorSpan {
                bytes: rest..row.len(),
                color: frame.theme.status_foreground,
            });
        }
        (row, spans)
    }

    /// The query's caret bar, before clipping.
    fn caret_rect(
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let picker = editor.picker()?;
        let line = shaped.get(0)?;
        let frame_box = Self::frame_box(area, frame);
        let x = line.carets().x(PROMPT.chars().count() + picker.cursor());
        Some(Rect::new(
            frame_box.x + PADDING.0 + x,
            frame_box.y + PADDING.1,
            BAR_WIDTH,
            frame.line_height,
        ))
    }
}

impl Component for Picker {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Overlay
    }

    fn hit(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        (editor.picker().is_some() && contains(Self::frame_box(area, frame), point))
            .then_some(Hit::Picker)
    }

    fn picker_rows(&self, area: Rect, frame: &Frame<'_>) -> Option<usize> {
        Some(Self::rows(Self::frame_box(area, frame), frame.line_height))
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(picker) = editor.picker() else {
            return;
        };
        let frame_box = Self::frame_box(area, frame);
        if is_empty(frame_box) {
            return;
        }
        lines.push(0, &format!("{PROMPT}{}", picker.query()));
        let stale = if picker.is_stale() { "…" } else { "" };
        lines.push(
            1,
            &format!("{}/{}{stale}", picker.matched(), picker.items().len()),
        );
        let rows = Self::rows(frame_box, frame.line_height);
        let room = Self::room(frame_box, frame);
        let columns = Self::columns(picker.items());
        for n in picker.scroll()..picker.scroll().saturating_add(rows).min(picker.len()) {
            let Some((item, indices)) = picker.row(n) else {
                continue;
            };
            let (shown, spans) = match &item.target {
                Target::Command(entry) => {
                    Self::command_row(&item.label, entry, indices, columns, room, frame)
                }
                Target::Path(_)
                | Target::Document(_)
                | Target::Spot(_)
                | Target::Project(_)
                | Target::Action { .. } => Self::label(&item.label, indices, room, frame),
            };
            lines.push_colored(n, RopeSlice::from(shown.as_str()), spans);
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let Some(picker) = editor.picker() else {
            return;
        };
        let frame_box = Self::frame_box(area, frame);
        if is_empty(frame_box) || shaped.len() < 2 {
            return;
        }
        push_clipped(
            &mut layer.under,
            frame_box,
            frame.theme.picker_background,
            frame_box,
        );
        let first = shaped.lines().start;
        let y = frame_box.y + PADDING.1;
        let rows_y = y + frame.line_height;
        let count_width = shaped.get(1).map_or(0.0, |line| line.width());
        let count_x = frame_box.x + frame_box.width - PADDING.0 - count_width;
        let input_clip = Rect::new(
            frame_box.x,
            frame_box.y,
            (count_x - PADDING.0 - frame_box.x).max(0.0),
            frame_box.height,
        );
        layer.text.push(TextRun {
            lines: first..first + 1,
            origin: (frame_box.x + PADDING.0, y),
            clip: input_clip,
            color: frame.theme.foreground,
        });
        layer.text.push(TextRun {
            lines: first + 1..first + 2,
            origin: (count_x, y),
            clip: frame_box,
            color: frame.theme.status_foreground,
        });
        let shown = shaped.len() - 2;
        if let Some(selected) = picker.selected()
            && let Some(n) = selected.checked_sub(picker.scroll())
            && n < shown
        {
            let rect = Rect::new(
                frame_box.x,
                rows_y + n as f32 * frame.line_height,
                frame_box.width,
                frame.line_height,
            );
            push_clipped(&mut layer.under, rect, frame.theme.selection, frame_box);
        }
        if shown > 0 {
            layer.text.push(TextRun {
                lines: first + 2..first + 2 + shown,
                origin: (frame_box.x + PADDING.0, rows_y),
                clip: frame_box,
                color: frame.theme.foreground,
            });
        }
        if frame.cursor_visible
            && let Some(bar) = Self::caret_rect(editor, area, frame, shaped)
        {
            push_clipped(&mut layer.over, bar, frame.theme.cursor, input_clip);
        }
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let frame_box = Self::frame_box(area, frame);
        if is_empty(frame_box) {
            return None;
        }
        clipped(Self::caret_rect(editor, area, frame, shaped)?, frame_box)
    }
}

/// `text` in at most `cells` chars, cut at the right with `…`, and how
/// many of its chars are kept.
fn cut_right(text: &str, cells: usize) -> (String, usize) {
    let len = text.chars().count();
    if len <= cells {
        return (text.to_owned(), len);
    }
    if cells == 0 {
        return (String::new(), 0);
    }
    let kept = snap_to_grapheme_prev(RopeSlice::from(text), cells - 1);
    let mut shown: String = text.chars().take(kept).collect();
    shown.push('…');
    (shown, kept)
}

fn pad(mut text: String, cells: usize) -> String {
    let len = text.chars().count();
    text.extend(std::iter::repeat_n(' ', cells.saturating_sub(len)));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fit_under_the_input_row() {
        let frame_box = |height| Rect::new(0.0, 0.0, 100.0, height);
        assert_eq!(Picker::rows(frame_box(0.0), 20.0), 0);
        assert_eq!(Picker::rows(frame_box(47.9), 20.0), 0);
        assert_eq!(Picker::rows(frame_box(48.0), 20.0), 1);
        assert_eq!(Picker::rows(frame_box(68.0), 20.0), 2);
        assert_eq!(Picker::rows(frame_box(68.0), 0.0), 0);
    }

    #[test]
    fn cells_are_cut_at_the_right() {
        assert_eq!(cut_right("abc", 3), ("abc".to_owned(), 3));
        assert_eq!(cut_right("abcd", 3), ("ab…".to_owned(), 2));
        assert_eq!(cut_right("abcd", 1), ("…".to_owned(), 0));
        assert_eq!(cut_right("abcd", 0), (String::new(), 0));
        assert_eq!(cut_right("ae\u{301}x", 3), ("a…".to_owned(), 1));
        assert_eq!(pad("ab".to_owned(), 4), "ab  ");
        assert_eq!(pad("abc".to_owned(), 2), "abc");
    }
}
