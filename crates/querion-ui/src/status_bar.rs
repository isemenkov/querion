use querion_core::Range;
use querion_editor::remote::RemoteStatus;
use querion_editor::{
    Diagnostic, Editor, Focus, Hits, INSERT_REGISTER, Mode, Prompt, Severity, ViewId,
    cursor_position, grapheme_column,
};
use querion_render::{Layer, Rect, TextRun};

use crate::component::{Component, Frame, Size, is_empty, push_clipped};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 2.0);
/// The mark of a language server in trouble, with icons off.
const SERVER_MARK: &str = "LSP!";

/// How the host of a remote Querion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    /// Connected or connecting.
    Up,
    /// It does not answer.
    Silent,
    Down,
}

/// One view's status line, the row at the bottom of its pane. For the
/// focused view: mode, the project's name (none for no project), file,
/// the modified and read-only icons (`[+]` and
/// `[RO]` with icons off) and the repository's branch
/// (`(1a2b3c4)` detached, `(no commits)` unborn) and the operation
/// stopped there (`MERGING`, `REBASING 2/5`, `CHERRY-PICKING`,
/// `REVERTING`) in `conflict` on the left; on the right a mark in
/// `diagnostic-error` while a language server of the file is in trouble
/// or has an error not seen yet, error and warning counts (`E2 W1`), pending
/// keys (with a prompt's `C-r` waiting for a register name), the search hit count (`3/12` on a hit, `12` off one, `100000+`
/// when capped, `…` while stale), the primary range and the range count
/// (`2/5`) when there is more than one range, a result grid's rows
/// (`1 200+ rows` while more can be read), cursor position, the
/// language's name, encoding and line ending, after the host
/// of a remote Querion (`connecting to <host>…`, `<host> disconnected` in
/// `diagnostic-error`, or `<host> is not answering  12s` in
/// `diagnostic-warning`), dimmed, and before it, in a database result,
/// its session (`<name> RO`, `connecting to <name>…`, or
/// `<name> disconnected` in `diagnostic-error`). The commit
/// message document shows as `commit`, and a view waiting for the file
/// of a restored session as that file. For another view only the file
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
        let file = editor.git_message_name(view.document()).map_or_else(
            || editor.waiting_name(id).unwrap_or_else(|| document.name()),
            str::to_owned,
        );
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
        let branch = editor
            .git_head_label(view.document())
            .map_or_default(|label| format!("  {label}"));
        let project = editor
            .project_name()
            .map_or_default(|name| format!("{name}  "));
        (
            format!("{mode}  {project}{file}{marks}{branch}"),
            parts.join("  "),
        )
    }

    /// The operation stopped in the focused view's repository, drawn
    /// after the left text; `None` for another view.
    #[must_use]
    pub fn operation(editor: &Editor, id: ViewId) -> Option<String> {
        if editor.focused_on() != Focus::View(id) {
            return None;
        }
        editor.git_operation_label(editor.view(id).ok()?.document())
    }

    /// The mark of the focused view's language servers, drawn before the
    /// right text; `None` for another view.
    #[must_use]
    pub fn server_mark(editor: &Editor, id: ViewId, icons: bool) -> Option<&'static str> {
        let trouble = editor.focused_on() == Focus::View(id)
            && editor.server_trouble(editor.view(id).ok()?.document());
        trouble.then(|| {
            if icons {
                Icon::Error.show(true)
            } else {
                SERVER_MARK
            }
        })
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

    /// The host segment of a remote Querion's focused view, and how the
    /// host is.
    #[must_use]
    pub fn remote(editor: &Editor, id: ViewId) -> Option<(String, HostState)> {
        if editor.focused_on() != Focus::View(id) {
            return None;
        }
        let remote = editor.remote()?;
        if let Some((silent, seconds)) = editor.activities().silent() {
            return Some((format!("{silent}  {seconds}s"), HostState::Silent));
        }
        Some(match remote.status {
            RemoteStatus::Connected => (remote.host.clone(), HostState::Up),
            RemoteStatus::Connecting => (format!("connecting to {}…", remote.host), HostState::Up),
            RemoteStatus::Down => (format!("{} disconnected", remote.host), HostState::Down),
        })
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
        if let Some(operation) = Self::operation(editor, self.view) {
            lines.push(2, &operation);
        }
        if let Some((remote, _)) = Self::remote(editor, self.view) {
            lines.push(3, &remote);
        }
        if let Some((session, _)) = Self::database(editor, self.view) {
            lines.push(4, &session);
        }
        if let Some(mark) = Self::server_mark(editor, self.view, frame.options.icons) {
            lines.push(5, mark);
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
        let operation = Self::operation(editor, self.view).is_some();
        if let (Some(left), true, Some(_)) = (shaped.get(0), operation, shaped.get(2)) {
            layer.text.push(TextRun {
                lines: first + 2..first + 3,
                origin: (area.x + PADDING.0 + left.width() + gap, y),
                clip: area,
                color: frame.theme.conflict,
            });
        }
        let at = 2 + usize::from(operation);
        let remote = Self::remote(editor, self.view);
        let database = Self::database(editor, self.view);
        let database_at = at + usize::from(remote.is_some());
        let mark_at = database_at + usize::from(database.is_some());
        let mut x = area.x + area.width - PADDING.0 - right.width();
        if Self::server_mark(editor, self.view, frame.options.icons).is_some()
            && let Some(mark) = shaped.get(mark_at)
        {
            x -= gap + mark.width();
            layer.text.push(TextRun {
                lines: first + mark_at..first + mark_at + 1,
                origin: (x, y),
                clip: area,
                color: frame.theme.error,
            });
        }
        if let (Some(session), Some((_, alert))) = (shaped.get(database_at), database) {
            x -= gap + session.width();
            layer.text.push(TextRun {
                lines: first + database_at..first + database_at + 1,
                origin: (x, y),
                clip: area,
                color: if alert {
                    frame.theme.error
                } else {
                    frame.theme.status_inactive_foreground
                },
            });
        }
        if let (Some(host), Some((_, host_state))) = (shaped.get(at), remote) {
            let at = first + at;
            layer.text.push(TextRun {
                lines: at..at + 1,
                origin: (x - gap - host.width(), y),
                clip: area,
                color: match host_state {
                    HostState::Up => frame.theme.status_inactive_foreground,
                    HostState::Silent => frame.theme.warning,
                    HostState::Down => frame.theme.error,
                },
            });
        }
    }
}
