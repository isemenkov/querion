use glyph_editor::{Editor, Mode, cursor_position, grapheme_column};
use glyph_render::{Layer, Rect, TextRun};

use crate::component::{Component, Frame, Size, is_empty, push_clipped};
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 2.0);
const SCRATCH: &str = "[scratch]";

/// One row at the bottom: mode, file, `[+]` when modified, `[RO]` when
/// read-only and the message on the left; pending keys, cursor position,
/// encoding and line ending on the right, for the focused view.
#[derive(Debug, Default, Clone, Copy)]
pub struct StatusBar;

impl StatusBar {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// The left and the right text.
    #[must_use]
    pub fn texts(editor: &Editor) -> (String, String) {
        let mode = match editor.mode() {
            Mode::Normal => "NOR",
            Mode::Insert => "INS",
        };
        let document = editor.focused_document();
        let file = document.path().map_or_else(
            || SCRATCH.to_owned(),
            |path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            },
        );
        let text = document.text().slice(..);
        let pos = cursor_position(text, editor.focused_view().selection().primary());
        let line = text.char_to_line(pos) + 1;
        let column = grapheme_column(text, pos) + 1;
        let ending = document.line_ending().name();
        let encoding = document.encoding().name();
        let pending = editor.pending();
        let right = if pending.is_empty() {
            format!("{line}:{column}  {encoding}  {ending}")
        } else {
            format!("{pending}  {line}:{column}  {encoding}  {ending}")
        };
        let mut left = format!("{mode}  {file}");
        if document.is_modified() {
            left.push_str(" [+]");
        }
        if document.read_only().is_some() {
            left.push_str(" [RO]");
        }
        if let Some(message) = editor.message() {
            left.push_str("  ");
            left.push_str(message);
        }
        (left, right)
    }
}

impl Component for StatusBar {
    fn size(&self, frame: &Frame<'_>) -> Size {
        Size::Height(frame.line_height + 2.0 * PADDING.1)
    }

    fn lines(&self, editor: &Editor, area: Rect, _frame: &Frame<'_>, lines: &mut Lines) {
        if is_empty(area) {
            return;
        }
        let (left, right) = Self::texts(editor);
        lines.push(0, &left);
        lines.push(1, &right);
    }

    fn render(
        &self,
        _editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        if is_empty(area) {
            return;
        }
        push_clipped(&mut layer.under, area, frame.theme.status_background, area);
        let Some(right) = shaped.get(1) else {
            return;
        };
        let first = shaped.lines().start;
        let y = area.y + PADDING.1;
        let color = frame.theme.status_foreground;
        layer.text.push(TextRun {
            lines: first..first + 1,
            origin: (area.x + PADDING.0, y),
            clip: area,
            color,
        });
        layer.text.push(TextRun {
            lines: first + 1..first + 2,
            origin: (area.x + area.width - PADDING.0 - right.width(), y),
            clip: area,
            color,
        });
    }
}
