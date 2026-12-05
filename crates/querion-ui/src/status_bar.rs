use querion_core::Range;
use querion_editor::{
    Diagnostic, Editor, Focus, Hits, INSERT_REGISTER, Mode, Prompt, Severity, ViewId,
    cursor_position, grapheme_column,
};
use querion_render::{Layer, Rect, TextRun};

use crate::component::{Component, Frame, Size, is_empty, push_clipped};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 2.0);
/// One view's status line, the row at the bottom of its pane. For the
/// focused view: mode, the project's name (none for no project), file
/// and the modified and read-only icons (`[+]` and `[RO]` with icons
/// off) on the left; on the right error and warning counts (`E2 W1`), pending
/// keys (with a prompt's `C-r` waiting for a register name), the search hit count (`3/12` on a hit, `12` off one, `100000+`
/// when capped, `…` while stale), the primary range and the range count
/// (`2/5`) when there is more than one range, a result grid's rows
/// (`1 200+ rows` while more can be read), cursor position, the
/// language's name, encoding and line ending, and before them, in a
/// database result, its session (`<name> RO`, `connecting to <name>…`,
/// or `<name> disconnected` in `diagnostic-error`), dimmed. A view
/// waiting for the file of a restored session shows as that file. For another view only the file
/// with its marks and the cursor position, dimmed.
#[derive(Debug, Clone, Copy)]
pub struct StatusBar {
    view: ViewId,
}

impl StatusBar {
    #[must_use]
    pub const fn new(view: ViewId) -> Self {
        Self { view }
    }

    /// The height of a status line.
    #[must_use]
    pub fn height(line_height: f32) -> f32 {
        line_height + 2.0 * PADDING.1
    }

    /// The left and the right text, marks as icons with `icons`; empty
    /// for a view that does not exist.
    #[must_use]
    pub fn texts(editor: &Editor, id: ViewId, icons: bool) -> (String, String) {
        let Some((view, document)) = editor
            .view(id)
            .ok()
            .and_then(|view| Some((view, editor.document(view.document()).ok()?)))
        else {
            return (String::new(), String::new());
        };
        let file = editor.waiting_name(id).unwrap_or_else(|| document.name());
        let text = document.text().slice(..);
        let selection = view.selection();
        let pos = cursor_position(text, selection.primary());
        let line = text.char_to_line(pos) + 1;
        let column = grapheme_column(text, pos) + 1;
        let mut marks = String::new();
        for (icon, shown) in [
            (Icon::Modified, document.is_modified()),
            (Icon::ReadOnly, document.read_only().is_some()),
        ] {
            if shown {
                marks.push(' ');
                marks.push_str(icon.show(icons));
            }
        }
        if editor.focused_on() != Focus::View(id) {
            return (format!("{file}{marks}"), format!("{line}:{column}"));
        }
        let mode = match editor.mode() {
            Mode::Normal => "NOR",
            Mode::Select => "SEL",
            Mode::Insert => "INS",
        };
        let ending = document.line_ending().name();
        let encoding = document.encoding().name();
        let pending = editor.pending();
        let mut parts = Vec::with_capacity(8);
        if let Some(counts) = counts(document.diagnostics()) {
            parts.push(counts);
        }
        if !pending.is_empty() {
            parts.push(pending.to_string());
        }
        if editor.prompt().is_some_and(Prompt::naming_register) {
            parts.push(INSERT_REGISTER.to_string());
        }
        if let Some(hits) = editor.search_hits() {
            parts.push(hit_count(hits, selection.primary()));
        }
        if selection.len() > 1 {
            parts.push(format!(
                "{}/{}",
                selection.primary_index() + 1,
                selection.len()
            ));
        }
        if let Some(rows) = editor.grid_rows_label(view.document()) {
            parts.push(rows);
        }
        parts.push(format!("{line}:{column}"));
        if let Some(language) = document.language() {
            parts.push(language.to_owned());
        }
        parts.push(encoding.to_owned());
        parts.push(ending.to_owned());
        let project = editor
            .project_name()
            .map_or_default(|name| format!("{name}  "));
        (format!("{mode}  {project}{file}{marks}"), parts.join("  "))
    }

    /// The session segment of the focused view's database result or bound
    /// document, and whether it shows as an error.
    #[must_use]
    pub fn database(editor: &Editor, id: ViewId) -> Option<(String, bool)> {
        if editor.focused_on() != Focus::View(id) {
            return None;
        }
        editor.database_status(editor.view(id).ok()?.document())
    }
}

/// `E2 W1`, a count left out at zero; `None` without either.
fn counts(diagnostics: &[Diagnostic]) -> Option<String> {
    let count = |severity| {
        diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .count()
    };
    let parts: Vec<String> = [
        ("E", count(Severity::Error)),
        ("W", count(Severity::Warning)),
    ]
    .into_iter()
    .filter(|&(_, n)| n > 0)
    .map(|(letter, n)| format!("{letter}{n}"))
    .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn hit_count(hits: &Hits, primary: Range) -> String {
    if hits.provisional() {
        return "…".to_owned();
    }
    let total = if hits.capped() {
        format!("{}+", hits.ranges().len())
    } else {
        hits.ranges().len().to_string()
    };
    match hits.index_of(primary) {
        Some(idx) => format!("{}/{total}", idx + 1),
        None => total,
    }
}

impl Component for StatusBar {
    fn size(&self, _editor: &Editor, frame: &Frame<'_>) -> Size {
        Size::Height(Self::height(frame.line_height))
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        if is_empty(area) {
            return;
        }
        let (left, right) = Self::texts(editor, self.view, frame.options.icons);
        lines.push(0, &left);
        lines.push(1, &right);
        if let Some((session, _)) = Self::database(editor, self.view) {
            lines.push(2, &session);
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
        push_clipped(&mut layer.under, area, frame.theme.status_background, area);
        let Some(right) = shaped.get(1) else {
            return;
        };
        let first = shaped.lines().start;
        let y = area.y + PADDING.1;
        let color = if editor.focused_on() == Focus::View(self.view) {
            frame.theme.status_foreground
        } else {
            frame.theme.status_inactive_foreground
        };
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
        let gap = 2.0 * frame.cell_width;
        let x = area.x + area.width - PADDING.0 - right.width();
        if let (Some(session), Some((_, alert))) =
            (shaped.get(2), Self::database(editor, self.view))
        {
            layer.text.push(TextRun {
                lines: first + 2..first + 3,
                origin: (x - gap - session.width(), y),
                clip: area,
                color: if alert {
                    frame.theme.error
                } else {
                    frame.theme.status_inactive_foreground
                },
            });
        }
    }
}
