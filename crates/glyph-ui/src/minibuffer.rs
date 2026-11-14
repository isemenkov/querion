use glyph_editor::{Editor, PromptKind};
use glyph_render::{Layer, Rect, TextRun, TextSystem};

use crate::component::{Component, Frame, Size, clipped, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 2.0);
const BAR_WIDTH: f32 = 2.0;

/// One row under the status bar: the open prompt, its label, input and a
/// bar caret, or else the message, or else the diagnostic under the
/// primary cursor. A line wider than the row scrolls left to keep the
/// caret in view. A secret prompt draws a lock before its label and,
/// as a terminal does, nothing of what is typed: the caret stays after
/// the label.
#[derive(Debug, Default, Clone, Copy)]
pub struct Minibuffer;

impl Minibuffer {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// The text shown and, with a prompt open, the caret's char offset in
    /// it; `icons` as `Options::icons`.
    #[must_use]
    pub fn text(editor: &Editor, icons: bool) -> (String, Option<usize>) {
        match editor.prompt() {
            Some(prompt) if *prompt.kind() == PromptKind::Secret => {
                let text = format!("{} {}", Icon::Secret.show(icons), prompt.label());
                let caret = text.chars().count();
                (text, Some(caret))
            }
            Some(prompt) => (
                format!("{}{}", prompt.label(), prompt.input()),
                Some(prompt.label().chars().count() + prompt.cursor()),
            ),
            None => (
                editor.message().map_or_else(
                    || {
                        editor
                            .diagnostic_at_cursor()
                            .map(glyph_editor::Diagnostic::summary)
                            .unwrap_or_default()
                    },
                    str::to_owned,
                ),
                None,
            ),
        }
    }

    /// The text's x origin and the caret bar, before clipping.
    fn place(
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> (f32, Option<Rect>) {
        let origin = area.x + PADDING.0;
        let (_, caret) = Self::text(editor, frame.options.icons);
        let (Some(offset), Some(line)) = (caret, shaped.get(0)) else {
            return (origin, None);
        };
        let x = line.carets().x(offset);
        let room = area.width - 2.0 * PADDING.0 - BAR_WIDTH;
        let scroll = (x - room).max(0.0);
        let origin = origin - scroll;
        let bar = Rect::new(origin + x, area.y + PADDING.1, BAR_WIDTH, frame.line_height);
        (origin, Some(bar))
    }
}

impl Minibuffer {
    pub(crate) fn height(line_height: f32) -> f32 {
        line_height + 2.0 * PADDING.1
    }
}

impl Component for Minibuffer {
    fn size(&self, _editor: &Editor, frame: &Frame<'_>) -> Size {
        Size::Height(Self::height(frame.line_height))
    }

    fn hit(
        &self,
        _editor: &Editor,
        area: Rect,
        _frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        contains(area, point).then_some(Hit::Minibuffer)
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        if is_empty(area) {
            return;
        }
        let (text, caret) = Self::text(editor, frame.options.icons);
        if !text.is_empty() || caret.is_some() {
            lines.push(0, &text);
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
        if is_empty(area) || shaped.is_empty() {
            return;
        }
        let (origin, bar) = Self::place(editor, area, frame, shaped);
        let first = shaped.lines().start;
        layer.text.push(TextRun {
            lines: first..first + 1,
            origin: (origin, area.y + PADDING.1),
            clip: area,
            color: frame.theme.foreground,
        });
        if frame.cursor_visible
            && let Some(bar) = bar
        {
            push_clipped(&mut layer.over, bar, frame.theme.cursor, area);
        }
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        if is_empty(area) {
            return None;
        }
        let (_, bar) = Self::place(editor, area, frame, shaped);
        clipped(bar?, area)
    }
}
