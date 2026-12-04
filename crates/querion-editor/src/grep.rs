//! Project grep in a picker, searched again as the query is typed and
//! frozen to rank its rows; the go-to-line picker; the file picker's
//! query prefixes that switch it to other pickers.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::{Rope, Selection};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::jump::{Spot, Where};
use crate::mode::Mode;
use crate::picker::{
    Cell, CellStyle, GrepKey, GrepOptions, Item, Items, Picker, PickerId, PickerKind, Prefix,
    Target, split_prefix,
};
use crate::request::Request;

/// Matches grep keeps at most; the search stops there.
pub const GREP_CAP: usize = 10_000;
/// Chars of a matched line shown at most.
const LINE_CHARS: usize = 300;
/// Chars shown before the match of a line cut to `LINE_CHARS`.
const LEAD_CHARS: usize = 100;

/// A match grep found: the file, the zero-based line, its text without
/// the line break, the matched chars of that text, and the char the
/// match starts at in the whole file when the file was read whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepMatch {
    pub path: PathBuf,
    pub line: usize,
    pub text: String,
    pub range: Range<usize>,
    pub start: Option<usize>,
}

/// An answer to `Request::Grep`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrepAnswer {
    /// More matches; once `done`, whether the search stopped at the cap.
    Matches {
        matches: Vec<GrepMatch>,
        done: bool,
        capped: bool,
    },
    /// The pattern is not a valid regex, or the search could not run.
    Failed(String),
}

/// What the editor keeps about grep beside its picker: the options the
/// next one opens with and the running search's counts.
#[derive(Debug, Default)]
pub(crate) struct GrepState {
    pub(crate) options: GrepOptions,
    files: HashSet<PathBuf>,
    matches: usize,
    capped: bool,
}

impl GrepState {
    /// Emptied for another project; the options stay.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            options: self.options,
            ..Self::default()
        };
    }
}

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "global_search",
    doc: "Search the text of the files under the project root.",
    run: global_search,
    scope: Scope::Global,
}];

#[allow(clippy::unnecessary_wraps)]
fn global_search(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().grep_picker("", 0);
    Ok(())
}

/// `text`'s chars from `from`, at most `LINE_CHARS`, with `…` before when
/// cut, and `range` moved to match.
fn cut_line(text: &str, range: &Range<usize>) -> (String, Range<usize>) {
    let chars: Vec<char> = text.chars().collect();
    let lead = chars.iter().take_while(|c| c.is_whitespace()).count();
    let lead = lead.min(range.start);
    let rest = chars.len() - lead;
    let (from, cut) = if rest > LINE_CHARS {
        let from = range
            .start
            .saturating_sub(LEAD_CHARS)
            .max(lead)
            .min(chars.len() - LINE_CHARS);
        (from, from > lead)
    } else {
        (lead, false)
    };
    let to = (from + LINE_CHARS).min(chars.len());
    let mut shown = String::new();
    if cut {
        shown.push('…');
    }
    shown.extend(&chars[from..to]);
    let shift = usize::from(cut);
    let start = range.start.clamp(from, to) - from + shift;
    let end = range.end.clamp(from, to) - from + shift;
    (shown, start..end)
}

impl Editor {
    /// The grep picker over the project root with `query` searched at
    /// once, the caret at `cursor`, the options of the last grep.
    pub(crate) fn grep_picker(&mut self, query: &str, cursor: usize) {
        let kind = PickerKind::Grep {
            root: self.project_root.clone(),
            options: self.pickers.grep.options,
            frozen: None,
        };
        if self.open_picker(kind, Items::default(), false).is_none() {
            return;
        }
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(query, cursor);
        }
        self.search_now(None);
    }

    /// Searches the open grep picker's text now: `text`, else its query.
    /// An empty one shows no rows.
    fn search_now(&mut self, text: Option<String>) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        let text = text.unwrap_or_else(|| picker.query().to_owned());
        if text.is_empty() {
            picker.stop_search();
            picker.replace_items(Items::default());
            picker.set_note(None);
            self.requests.push(Request::CancelGrep {
                picker: picker.id(),
            });
            return;
        }
        let search = picker.search_text(&text);
        self.ask_grep(search, text);
    }

    fn ask_grep(&mut self, search: u64, pattern: String) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        let PickerKind::Grep { root, options, .. } = picker.kind().clone() else {
            return;
        };
        let id = picker.id();
        self.pickers.grep.files.clear();
        self.pickers.grep.matches = 0;
        self.pickers.grep.capped = false;
        let documents: Vec<(PathBuf, Rope)> = self
            .documents
            .values()
            .filter(|doc| doc.is_modified())
            .filter_map(|doc| Some((doc.path()?.to_path_buf(), doc.rope.clone())))
            .collect();
        self.requests.push(Request::Grep {
            picker: id,
            search,
            root,
            pattern,
            options,
            documents,
        });
        let note = self.grep_note();
        if let Some(picker) = &mut self.window.picker {
            picker.set_note(Some(note));
        }
    }

    /// After a key: a live picker's typed query waits for a pause; the
    /// go-to-line rows follow the query.
    pub(crate) fn note_live_query(&mut self, now: Instant) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        picker.note_query(now);
        if let PickerKind::Line { document } = *picker.kind() {
            self.refresh_line_picker(document);
        }
    }

    /// When the open picker's typed query is to be searched.
    pub(crate) fn grep_deadline(&self) -> Option<Instant> {
        self.window.picker.as_ref().and_then(Picker::search_due)
    }

    pub(crate) fn grep_tick(&mut self, now: Instant) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        if picker.search_due().is_none_or(|due| due > now) {
            return;
        }
        if picker.query().is_empty() {
            self.search_now(None);
            return;
        }
        let query = picker.query().to_owned();
        if let Some(search) = picker.start_search(now) {
            self.ask_grep(search, query);
        }
    }

    /// An answer to `Request::Grep`: taken when `picker` is the open grep
    /// picker and `search` its newest. The first matches replace the rows
    /// shown; once done the rows are sorted by path, then line, the
    /// selection kept on its row. A failure keeps the rows and says why.
    /// True when taken.
    pub(crate) fn grep_result_here(
        &mut self,
        picker: PickerId,
        search: u64,
        answer: GrepAnswer,
    ) -> bool {
        let Some(open) = &self.window.picker else {
            return false;
        };
        let PickerKind::Grep { root, .. } = open.kind() else {
            return false;
        };
        if open.id() != picker || open.search() != search {
            return false;
        }
        let root = root.clone();
        match answer {
            GrepAnswer::Failed(message) => {
                if let Some(open) = &mut self.window.picker {
                    open.search_failed();
                    open.set_note(Some(message));
                }
            }
            GrepAnswer::Matches {
                matches,
                done,
                capped,
            } => {
                let state = &mut self.pickers.grep;
                state.matches += matches.len();
                state.capped |= capped;
                for found in &matches {
                    if !state.files.contains(&found.path) {
                        state.files.insert(found.path.clone());
                    }
                }
                let items: Vec<Item> = matches
                    .iter()
                    .map(|found| self.grep_item(&root, found))
                    .collect();
                let note = self.grep_note();
                if let Some(open) = &mut self.window.picker {
                    open.append(items, done);
                    if done {
                        let mut sorted: Vec<Item> = open.items().iter().cloned().collect();
                        sorted.sort_by_cached_key(sort_key);
                        open.replace_items(sorted.into_iter().collect());
                    }
                    open.set_note(Some(note));
                }
            }
        }
        true
    }

    /// `<matches> in <files> files`, `+` after the matches at the cap.
    fn grep_note(&self) -> String {
        let state = &self.pickers.grep;
        let capped = if state.capped { "+" } else { "" };
        let files = state.files.len();
        let noun = if files == 1 { "file" } else { "files" };
        format!("{}{capped} in {files} {noun}", state.matches)
    }

    /// The row of a match: its path relative to `root`, `<line>:<col>`
    /// and the line, the match marked; the target the match's place,
    /// in its open document when there is one.
    fn grep_item(&self, root: &Path, found: &GrepMatch) -> Item {
        let label = found
            .path
            .strip_prefix(root)
            .unwrap_or(&found.path)
            .to_string_lossy()
            .into_owned();
        let (text, hit) = cut_line(&found.text, &found.range);
        let place = format!("{}:{}", found.line + 1, found.range.start + 1);
        let cells = [
            Cell::file_icon(&label),
            Cell::matched(label),
            Cell::styled(place, CellStyle::Dim),
            Cell::matched(text).with_hits([hit]),
        ];
        Item::new(cells, Target::Spot(self.grep_spot(found)))
    }

    fn grep_spot(&self, found: &GrepMatch) -> Spot {
        let len = found.range.end - found.range.start;
        if let Some(id) = self.document_at(&found.path)
            && let Some(doc) = self.documents.get(&id)
        {
            let text = doc.rope.slice(..);
            let line = found.line.min(text.len_lines().saturating_sub(1));
            let start = (text.line_to_char(line) + found.range.start).min(text.len_chars());
            let end = (start + len).min(text.len_chars());
            return Spot {
                at: Where::Open(id),
                selection: Selection::single(start, end),
            };
        }
        Spot {
            at: Where::Closed {
                path: found.path.clone(),
                line: found.line,
                column: found.range.start,
            },
            selection: found.start.map_or_else(
                || Selection::point(0),
                |start| Selection::single(start, start + len),
            ),
        }
    }

    /// `A-r`, `A-c` and `A-w` toggle an option and search again; `A-f`
    /// keeps the rows to rank them with the query, or goes back to
    /// searching the frozen text.
    pub(crate) fn grep_key(&mut self, key: GrepKey) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        let PickerKind::Grep {
            root,
            mut options,
            frozen,
        } = picker.kind().clone()
        else {
            return;
        };
        match (key, frozen) {
            (GrepKey::Freeze, Some(text)) => {
                picker.set_kind(PickerKind::Grep {
                    root,
                    options,
                    frozen: None,
                });
                picker.set_query(&text, text.chars().count());
                self.search_now(None);
            }
            (GrepKey::Freeze, None) => {
                let text = picker.query().to_owned();
                if text.is_empty() {
                    return;
                }
                let walking = picker.walking();
                picker.stop_search();
                if walking {
                    let mut sorted: Vec<Item> = picker.items().iter().cloned().collect();
                    sorted.sort_by_cached_key(sort_key);
                    picker.replace_items(sorted.into_iter().collect());
                }
                picker.set_kind(PickerKind::Grep {
                    root,
                    options,
                    frozen: Some(text),
                });
                picker.set_query("", 0);
                picker.set_note(None);
                self.requests.push(Request::CancelGrep {
                    picker: picker.id(),
                });
            }
            (_, Some(_)) => {}
            (toggle, None) => {
                match toggle {
                    GrepKey::Regex => options.regex = !options.regex,
                    GrepKey::Case => options.case = !options.case,
                    GrepKey::Word => options.word = !options.word,
                    GrepKey::Freeze => {}
                }
                self.pickers.grep.options = options;
                picker.set_kind(PickerKind::Grep {
                    root,
                    options,
                    frozen: None,
                });
                self.search_now(None);
            }
        }
    }

    /// Opens grep again as it was closed: its options, its query or
    /// frozen text searched again.
    pub(crate) fn resume_grep(
        &mut self,
        kind: PickerKind,
        query: &str,
        cursor: usize,
    ) -> Option<PickerId> {
        let PickerKind::Grep { frozen, .. } = &kind else {
            return None;
        };
        let frozen = frozen.clone();
        let id = self.open_picker(kind, Items::default(), false)?;
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(query, cursor);
        }
        self.search_now(frozen);
        Some(id)
    }

    /// The go-to-line picker of the focused document, `query` typed, the
    /// caret at `cursor`.
    pub(crate) fn line_picker(&mut self, query: &str, cursor: usize) {
        let document = self.focused_view().document();
        let kind = PickerKind::Line { document };
        if self.open_picker(kind, Items::default(), false).is_none() {
            return;
        }
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(query, cursor);
        }
        self.refresh_line_picker(document);
    }

    /// The go-to-line row for the query: `go to line <n>` or `go to line
    /// <n>, column <c>`, the line kept on the text; none, and what to type,
    /// for an empty query or one that is not a line.
    fn refresh_line_picker(&mut self, document: DocumentId) {
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let Some(picker) = &self.window.picker else {
            return;
        };
        let text = doc.rope.slice(..);
        let lines = text.len_lines().max(1);
        let lines = if text.len_chars() > 0 && text.char(text.len_chars() - 1) == '\n' {
            lines - 1
        } else {
            lines
        }
        .max(1);
        let query = picker.query().trim();
        let parsed = parse_line(query);
        let (items, note): (Items, String) = match parsed {
            Some((line, column)) => {
                let line = line.clamp(1, lines);
                let start = text.line_to_char(line - 1);
                let len = querion_core::position::line_content_len(text, line - 1).unwrap_or(0);
                let (label, at) = match column {
                    Some(column) => {
                        let column = column.max(1);
                        (
                            format!("go to line {line}, column {column}"),
                            start + (column - 1).min(len),
                        )
                    }
                    None => (format!("go to line {line}"), start),
                };
                let spot = Spot {
                    at: Where::Open(document),
                    selection: Selection::point(at),
                };
                let item = Item::new([Cell::matched(label)], Target::Spot(spot));
                (std::iter::once(item).collect(), format!("1–{lines}"))
            }
            None if query.is_empty() => {
                let primary = self.focused_view().selection.primary();
                let pos = cursor::cursor_position(text, primary);
                let now = text.char_to_line(pos.min(text.len_chars())) + 1;
                (
                    Items::default(),
                    format!("line {now} of {lines}, type a line number"),
                )
            }
            None => (Items::default(), "not a line number".to_owned()),
        };
        if let Some(picker) = &mut self.window.picker {
            picker.replace_items(items);
            picker.set_note(Some(note));
        }
    }

    /// The `?` list: each prefix, what it opens; `query` typed, the
    /// caret at `cursor`.
    pub(crate) fn prefix_picker(&mut self, query: &str, cursor: usize) {
        let items: Items = Prefix::ALL
            .into_iter()
            .map(|prefix| {
                Item::new(
                    [
                        Cell::styled(prefix.char().to_string(), CellStyle::Mark),
                        Cell::matched(prefix.label()),
                        Cell::styled(prefix.doc(), CellStyle::Dim),
                    ],
                    Target::Prefix(prefix),
                )
            })
            .collect();
        if self
            .open_picker(PickerKind::Prefixes, items, false)
            .is_some()
            && let Some(picker) = &mut self.window.picker
        {
            picker.set_query(query, cursor);
        }
    }

    /// Opens the picker `prefix` names with `rest` typed, the caret at
    /// `cursor`; the new picker remembers the prefix.
    pub(crate) fn open_prefix(&mut self, prefix: Prefix, rest: &str, cursor: usize) {
        let before = self.window.picker.as_ref().map(Picker::id);
        match prefix {
            Prefix::Commands => {
                self.command_palette(None, None);
                if let Some(picker) = &mut self.window.picker
                    && Some(picker.id()) != before
                {
                    picker.set_query(rest, cursor);
                }
            }
            Prefix::Grep => self.grep_picker(rest, cursor),
            Prefix::Line => self.line_picker(rest, cursor),
            Prefix::Help => self.prefix_picker(rest, cursor),
            Prefix::Outline => self.open_outline(None, rest, cursor),
            Prefix::WorkspaceSymbols => self.open_workspace_symbols(rest, cursor),
        }
        if let Some(picker) = &mut self.window.picker
            && Some(picker.id()) != before
        {
            picker.set_prefix(Some(prefix));
        }
    }

    /// The file picker's query starting with a prefix on switches to its
    /// picker.
    pub(crate) fn switch_typed_prefix(&mut self) {
        let Some(picker) = &self.window.picker else {
            return;
        };
        if !matches!(picker.kind(), PickerKind::Files { .. }) || self.window.mode == Mode::Insert {
            return;
        }
        let query = picker.query().to_owned();
        let cursor = picker.cursor().saturating_sub(1);
        let Some((prefix, rest)) = split_prefix(&query) else {
            return;
        };
        let rest = rest.to_owned();
        self.open_prefix(prefix, &rest, cursor);
    }

    /// The prefix deleted: back to the file picker with the query kept.
    pub(crate) fn drop_prefix(&mut self) {
        let Some(picker) = &self.window.picker else {
            return;
        };
        let query = picker.query().to_owned();
        self.file_picker();
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(&query, 0);
        }
    }
}

/// `<line>` or `<line>:<column>`, one-based.
fn parse_line(query: &str) -> Option<(usize, Option<usize>)> {
    let (line, column) = match query.split_once([':', ',']) {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (query, None),
    };
    let line = line.parse().ok()?;
    let column = match column {
        Some("") | None => None,
        Some(column) => Some(column.parse().ok()?),
    };
    Some((line, column))
}

/// A grep row's place: its path, then line and column.
fn sort_key(item: &Item) -> (Box<str>, usize, usize) {
    let text = |n: usize| item.cells.get(n).map_or("", |cell| &cell.text);
    let (line, column) = text(2).split_once(':').unwrap_or_default();
    (
        text(1).into(),
        line.parse().unwrap_or(0),
        column.parse().unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_show_the_match_after_a_cut() {
        assert_eq!(
            cut_line("    let x = 1;", &(8..9)),
            ("let x = 1;".to_owned(), 4..5)
        );
        assert_eq!(cut_line("  ", &(0..2)), ("  ".to_owned(), 0..2));
        let long: String = "a".repeat(500) + "match" + &"b".repeat(500);
        let (shown, hit) = cut_line(&long, &(500..505));
        assert_eq!(shown.chars().count(), LINE_CHARS + 1);
        assert!(shown.starts_with('…'));
        assert_eq!(
            &shown.chars().skip(hit.start).take(5).collect::<String>(),
            "match"
        );
        let start: String = "match".to_owned() + &"b".repeat(400);
        let (shown, hit) = cut_line(&start, &(0..5));
        assert_eq!((shown.chars().count(), hit), (LINE_CHARS, 0..5));
        let end: String = "a".repeat(400) + "match";
        let (shown, hit) = cut_line(&end, &(400..405));
        assert_eq!(shown.chars().count(), LINE_CHARS + 1);
        assert_eq!(hit, 296..301);
    }

    #[test]
    fn line_queries_are_a_line_and_maybe_a_column() {
        assert_eq!(parse_line("12"), Some((12, None)));
        assert_eq!(parse_line("12:4"), Some((12, Some(4))));
        assert_eq!(parse_line("12,4"), Some((12, Some(4))));
        assert_eq!(parse_line("12:"), Some((12, None)));
        assert_eq!(parse_line("x"), None);
        assert_eq!(parse_line("1:y"), None);
        assert_eq!(parse_line(""), None);
    }
}
