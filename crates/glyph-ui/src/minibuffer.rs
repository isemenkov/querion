use glyph_core::RopeSlice;
use glyph_core::grapheme::snap_to_grapheme_prev;
use glyph_editor::{Editor, PromptKind};
use glyph_render::{ColorSpan, Face, Layer, Rect, TextRun, TextSystem};

use crate::component::{Component, Frame, Size, clipped, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::spinner;

const PADDING: (f32, f32) = (8.0, 2.0);
const BAR_WIDTH: f32 = 2.0;
/// Between the parts of the loader's text.
const GAP: &str = "  ";

/// One row under the status bar: the open prompt, its label, input and a
/// bar caret, or else the message, or else the diagnostic under the
/// primary cursor. A line wider than the row scrolls left to keep the
/// caret in view. A secret prompt draws a lock before its label and,
/// as a terminal does, nothing of what is typed: the caret stays after
/// the label. With linked windows the right end shows the windows icon
/// and this window's number of the count. Left of it, while background
/// work the user waits for runs, the loader: a spinner, what runs, its
/// seconds and the number of others, in at most half the row, or with a
/// prompt open the spinner and the seconds alone. The line is cut before
/// what is at the right end.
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

    /// The loader's text in at most `cells`, the label cut with a `…`,
    /// and where what follows the label starts; with a prompt open only
    /// the seconds. Empty when nothing of it is left.
    #[must_use]
    pub fn loader_text(editor: &Editor, cells: usize) -> Option<(String, usize)> {
        let loader = editor.loader()?;
        let seconds = loader.seconds.map(|seconds| format!("{seconds}s"));
        if editor.prompt().is_some() {
            let text = seconds.unwrap_or_default();
            let fits = text.len() <= cells;
            return Some((if fits { text } else { String::new() }, 0));
        }
        let others = (loader.others > 0).then(|| format!("+{}", loader.others));
        let mut tail = String::new();
        for part in [seconds, others].into_iter().flatten() {
            tail.push_str(GAP);
            tail.push_str(&part);
        }
        let room = cells.saturating_sub(tail.len());
        if room == 0 {
            return Some((String::new(), 0));
        }
        let label = cut(&loader.label, room);
        let start = label.len();
        Some((label + &tail, start))
    }

    /// The cells the loader's text may take: its half of the row less the
    /// spinner.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn loader_cells(area: Rect, frame: &Frame<'_>) -> usize {
        if frame.cell_width <= 0.0 {
            return 0;
        }
        let taken = PADDING.0 + spinner::width(frame.line_height) + frame.cell_width;
        ((area.width / 2.0 - taken) / frame.cell_width)
            .floor()
            .max(0.0) as usize
    }

    /// The loader's text in `area`, when it shows.
    fn loader(editor: &Editor, area: Rect, frame: &Frame<'_>) -> Option<(String, usize)> {
        if area.width / 2.0 < PADDING.0 + spinner::width(frame.line_height) {
            return None;
        }
        Self::loader_text(editor, Self::loader_cells(area, frame))
    }

    /// Where the parts at the right end go, from the widths of their
    /// shaped lines.
    fn right(editor: &Editor, area: Rect, frame: &Frame<'_>, shaped: &Shaped<'_>) -> Right {
        let icons = frame.options.icons;
        let mut at = usize::from(Self::has_text(editor, icons));
        let mut edge = area.x + area.width - PADDING.0;
        let mut right = Right::default();
        if Self::indicator(editor, icons).is_some() {
            edge -= shaped.get(at).map_or(0.0, |line| line.width());
            right.indicator = Some((at, edge.max(area.x)));
            right.end = Some(edge);
            at += 1;
        }
        if let Some((text, _)) = Self::loader(editor, area, frame) {
            if right.indicator.is_some() {
                edge -= 2.0 * frame.cell_width;
            }
            if !text.is_empty() {
                edge -= shaped.get(at).map_or(0.0, |line| line.width());
                right.loader = Some((at, edge));
                edge -= frame.cell_width;
            }
            edge -= spinner::width(frame.line_height);
            right.spinner = Some(edge);
            right.end = Some(edge);
        }
        right
    }

    /// The area the text line may take: the row's, less what is at its
    /// right end and a gap before it.
    fn text_area(editor: &Editor, area: Rect, frame: &Frame<'_>, shaped: &Shaped<'_>) -> Rect {
        let Some(end) = Self::right(editor, area, frame, shaped).end else {
            return area;
        };
        let width = (end - PADDING.0 - area.x).max(0.0);
        Rect::new(area.x, area.y, width, area.height)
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

/// Where what lies at the right end is drawn: the shaped line of a text
/// and its x.
#[derive(Debug, Default, Clone, Copy)]
struct Right {
    indicator: Option<(usize, f32)>,
    loader: Option<(usize, f32)>,
    spinner: Option<f32>,
    /// The left end of it all, when there is any.
    end: Option<f32>,
}

/// `text` in at most `cells` chars, cut at the right before a `…`.
fn cut(text: &str, cells: usize) -> String {
    if text.chars().count() <= cells {
        return text.to_owned();
    }
    let kept = snap_to_grapheme_prev(RopeSlice::from(text), cells.saturating_sub(1));
    let mut shown: String = text.chars().take(kept).collect();
    shown.push('…');
    shown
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
        if let Some((text, tail)) = Self::loader(editor, area, frame)
            && !text.is_empty()
        {
            let spans = (tail < text.len()).then_some(ColorSpan {
                bytes: tail..text.len(),
                color: frame.theme.status_inactive_foreground,
                face: Face::Regular,
            });
            lines.push_str_colored(2, &text, spans);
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
        if is_empty(area) {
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
        let right = Self::right(editor, area, frame, shaped);
        if let Some((at, x)) = right.indicator.filter(|&(at, _)| at < shaped.len()) {
            layer.text.push(TextRun {
                lines: first + at..first + at + 1,
                origin: (x, area.y + PADDING.1),
                clip: area,
                color: frame.theme.status_inactive_foreground,
            });
        }
        let warning = editor.loader().is_some_and(|loader| loader.warning);
        let color = if warning {
            frame.theme.warning
        } else {
            frame.theme.status_foreground
        };
        if let Some((at, x)) = right.loader.filter(|&(at, _)| at < shaped.len()) {
            layer.text.push(TextRun {
                lines: first + at..first + at + 1,
                origin: (x, area.y + PADDING.1),
                clip: area,
                color,
            });
        }
        if let Some(x) = right.spinner {
            spinner::draw(
                (x, area.y + PADDING.1),
                frame.line_height,
                frame.spinner,
                color,
                area,
                &mut layer.over,
            );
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
