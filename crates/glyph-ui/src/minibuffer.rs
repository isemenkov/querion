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
/// the label. With linked windows the right end shows the windows icon
/// and this window's number of the count, and the line is cut before it.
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
                            .map_or_default(glyph_editor::Diagnostic::summary)
                    },
                    str::to_owned,
                ),
                None,
            ),
        }
    }

    /// With two or more windows: the windows icon, or brackets with
    /// `icons` off, around this window's number and the count.
    #[must_use]
    pub fn indicator(editor: &Editor, icons: bool) -> Option<String> {
        let (number, count) = editor.window_number(editor.active_window())?;
        (count > 1).then(|| {
            if icons {
                format!("{} {number}/{count}", Icon::Windows.show(true))
            } else {
                format!("[{number}/{count}]")
            }
        })
    }

    /// Whether the text line is drawn: there is text or a caret.
    fn has_text(editor: &Editor, icons: bool) -> bool {
        let (text, caret) = Self::text(editor, icons);
        !text.is_empty() || caret.is_some()
    }

    /// The area the text line may take: the row's, less the indicator's
    /// width and a gap before it.
    fn text_area(editor: &Editor, area: Rect, frame: &Frame<'_>, shaped: &Shaped<'_>) -> Rect {
        let icons = frame.options.icons;
        if Self::indicator(editor, icons).is_none() {
            return area;
        }
        let at = usize::from(Self::has_text(editor, icons));
        let width = shaped.get(at).map_or(0.0, |line| line.width());
        let cut = (width + 2.0 * PADDING.0).min(area.width);
        Rect::new(area.x, area.y, area.width - cut, area.height)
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
        let area = Self::text_area(editor, area, frame, shaped);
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
        if let Some(indicator) = Self::indicator(editor, frame.options.icons) {
            lines.push(1, &indicator);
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
        let icons = frame.options.icons;
        let first = shaped.lines().start;
        let text_area = Self::text_area(editor, area, frame, shaped);
        let has_text = Self::has_text(editor, icons);
        if has_text {
            let (origin, bar) = Self::place(editor, area, frame, shaped);
            layer.text.push(TextRun {
                lines: first..first + 1,
                origin: (origin, area.y + PADDING.1),
                clip: text_area,
                color: frame.theme.foreground,
            });
            if frame.cursor_visible
                && let Some(bar) = bar
            {
                push_clipped(&mut layer.over, bar, frame.theme.cursor, text_area);
            }
        }
        let at = usize::from(has_text);
        if Self::indicator(editor, icons).is_some()
            && let Some(line) = shaped.get(at)
        {
            let x = area.x + area.width - PADDING.0 - line.width();
            layer.text.push(TextRun {
                lines: first + at..first + at + 1,
                origin: (x.max(area.x), area.y + PADDING.1),
                clip: area,
                color: frame.theme.status_inactive_foreground,
            });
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
        clipped(bar?, Self::text_area(editor, area, frame, shaped))
    }
}
