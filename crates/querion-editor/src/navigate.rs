//! Going to a symbol's definition and its kin, and listing its
//! references, through the document's language server. Each request
//! carries a sequence number; an answer is dropped unless it is the
//! latest one asked and the user stayed where it was asked: same
//! document text, same focused view, same primary range.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_core::position::{Encoding as PositionEncoding, LineCol, clamped_char};
use querion_core::{Range, RopeSlice, Selection};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::format::FormatAsk;
use crate::jump::{Spot, Where};
use crate::picker::{Cell, CellStyle, Item, PickerKind, Target};
use crate::popup::ServerFeatures;
use crate::request::Request;
use crate::server_messages::ServerFailure;
use crate::sync;
use crate::view::ViewId;
use crate::window::WindowId;
use crate::workspace_edit::{ActionList, PendingEdit, RenameAsk};

pub(crate) const BUILTIN: [Command; 5] = [
    Command {
        name: "goto_definition",
        doc: "Go to the definition of the symbol under the cursor; several open a picker.",
        run: goto_definition,
        scope: Scope::Text,
    },
    Command {
        name: "goto_declaration",
        doc: "Go to the declaration of the symbol under the cursor.",
        run: goto_declaration,
        scope: Scope::Text,
    },
    Command {
        name: "goto_type_definition",
        doc: "Go to the definition of the type of the symbol under the cursor.",
        run: goto_type_definition,
        scope: Scope::Text,
    },
    Command {
        name: "goto_implementation",
        doc: "Go to the implementations of the symbol under the cursor.",
        run: goto_implementation,
        scope: Scope::Text,
    },
    Command {
        name: "goto_references",
        doc: "Pick from the references to the symbol under the cursor.",
        run: goto_references,
        scope: Scope::Text,
    },
];

/// Chars of a line shown in a location row.
const LINE_TEXT_CHARS: usize = 120;

/// From then on an answer that comes after the cursor moved is said to
/// have come, before it is dropped.
const LATE: Duration = Duration::from_secs(1);

/// Asks whose window is kept for their answer; older answers act in the
/// active window.
const ASKS_REMEMBERED: usize = 256;
/// Start columns up to this many units are found by walking the line.
const UNIT_SCAN: usize = 256;

const NO_SERVER: &str = "no language server for this file";

const fn unit_width(c: char, encoding: PositionEncoding) -> usize {
    match encoding {
        PositionEncoding::Utf8 => c.len_utf8(),
        PositionEncoding::Utf16 => c.len_utf16(),
        PositionEncoding::Utf32 => 1,
    }
}

/// What a go-to request looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GotoKind {
    Definition,
    Declaration,
    TypeDefinition,
    Implementation,
    References,
}

impl GotoKind {
    /// The feature's name in messages.
    #[must_use]
    pub const fn feature(self) -> &'static str {
        match self {
            Self::Definition => "definition",
            Self::Declaration => "declaration",
            Self::TypeDefinition => "type definition",
            Self::Implementation => "implementation",
            Self::References => "references",
        }
    }

    /// The picker's title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Definition => "definitions",
            Self::Declaration => "declarations",
            Self::TypeDefinition => "type definitions",
            Self::Implementation => "implementations",
            Self::References => "references",
        }
    }

    const fn offered(self, features: &ServerFeatures) -> bool {
        match self {
            Self::Definition => features.definition,
            Self::Declaration => features.declaration,
            Self::TypeDefinition => features.type_definition,
            Self::Implementation => features.implementation,
            Self::References => features.references,
        }
    }
}

/// A place a server named, in chars of the text it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// The open document at `path`, when it was open as the answer came.
    pub document: Option<DocumentId>,
    /// `None` when the file could not be read: only the line is known.
    pub range: Option<(usize, usize)>,
    /// Zero-based line and grapheme column of the range's start.
    pub line: usize,
    pub column: usize,
    /// The line's first chars, trimmed.
    pub text: Option<String>,
}

impl Location {
    /// The chars `start..end` of `text`, the text of the document or file
    /// at `path`.
    #[must_use]
    pub fn in_text(
        path: PathBuf,
        document: Option<DocumentId>,
        text: RopeSlice<'_>,
        start: usize,
        end: usize,
    ) -> Self {
        let start = start.min(text.len_chars());
        let end = end.clamp(start, text.len_chars());
        let line = cursor::line_of(text, start);
        let before = start - text.line_to_char(line);
        let head: String = text
            .line(line)
            .chars()
            .take(before.max(LINE_TEXT_CHARS))
            .collect();
        let cut = head
            .char_indices()
            .nth(before)
            .map_or(head.len(), |(at, _)| at);
        let prefix = &head[..cut];
        let column = if prefix.is_ascii() {
            before
        } else {
            cursor::grapheme_column(RopeSlice::from(prefix), before)
        };
        let shown: String = head.chars().take(LINE_TEXT_CHARS).collect();
        Self {
            path,
            document,
            range: Some((start, end)),
            line,
            column,
            text: Some(shown.trim().to_owned()),
        }
    }

    /// The range from `start` to `end`, columns in code units of
    /// `encoding` as a language server gives them, clamped to `text`;
    /// the start's line is read once.
    #[must_use]
    pub fn from_units(
        path: PathBuf,
        document: Option<DocumentId>,
        text: RopeSlice<'_>,
        start: LineCol,
        end: LineCol,
        encoding: PositionEncoding,
    ) -> Self {
        if start.line >= text.len_lines() || start.col > UNIT_SCAN {
            let from = clamped_char(text, start.line, start.col, encoding);
            let to = clamped_char(text, end.line, end.col, encoding);
            return Self::in_text(path, document, text, from, to);
        }
        let line_start = text.line_to_char(start.line);
        let mut head = String::new();
        let (mut units, mut before, mut taken) = (0, None, 0);
        let mut end_at = None;
        for c in text.line(start.line).chars() {
            if c == '\n' || c == '\r' {
                break;
            }
            if before.is_none() && units + unit_width(c, encoding) > start.col {
                before = Some(taken);
            }
            if end.line == start.line
                && end_at.is_none()
                && units + unit_width(c, encoding) > end.col
            {
                end_at = Some(taken);
            }
            if before.is_some()
                && taken >= LINE_TEXT_CHARS
                && (end_at.is_some() || end.line != start.line)
            {
                break;
            }
            units += unit_width(c, encoding);
            head.push(c);
            taken += 1;
        }
        let before = before.unwrap_or(taken);
        let from = line_start + before;
        let to = if end.line == start.line {
            line_start + end_at.unwrap_or(taken).max(before)
        } else {
            clamped_char(text, end.line, end.col, encoding).max(from)
        };
        let cut = head
            .char_indices()
            .nth(before)
            .map_or(head.len(), |(at, _)| at);
        let prefix = &head[..cut];
        let column = if prefix.is_ascii() {
            before
        } else {
            cursor::grapheme_column(RopeSlice::from(prefix), before)
        };
        let shown: String = head.chars().take(LINE_TEXT_CHARS).collect();
        Self {
            path,
            document,
            range: Some((from, to)),
            line: start.line,
            column,
            text: Some(shown.trim().to_owned()),
        }
    }

    /// A place in a file that could not be read, from its line alone.
    #[must_use]
    pub const fn line_only(path: PathBuf, line: usize) -> Self {
        Self {
            path,
            document: None,
            range: None,
            line,
            column: 0,
            text: None,
        }
    }
}

/// Where a request was made: an answer is for nowhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    pub(crate) seq: u64,
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) view: ViewId,
    pub(crate) range: Range,
}

/// The language server requests of the navigation and edit commands
/// waiting for answers.
#[derive(Debug, Default)]
pub(crate) struct Asks {
    seq: u64,
    /// The window each recent ask came from.
    from: BTreeMap<u64, WindowId>,
    /// The newest go to, and when it was asked.
    pub(crate) goto: Option<(GotoKind, Ask, Instant)>,
    pub(crate) rename: Option<RenameAsk>,
    pub(crate) actions: Option<ActionList>,
    pub(crate) edit: Option<PendingEdit>,
    pub(crate) formats: BTreeMap<DocumentId, FormatAsk>,
    /// A quit asked for while saves wait for formatting; true when
    /// forced.
    pub(crate) quit: Option<bool>,
}

impl Asks {
    /// Emptied for another project; the sequence goes on.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Self::default()
        };
    }

    pub(crate) fn next_seq(&mut self, window: WindowId) -> u64 {
        self.seq += 1;
        self.from.insert(self.seq, window);
        if self.from.len() > ASKS_REMEMBERED {
            self.from.pop_first();
        }
        self.seq
    }

    pub(crate) fn window_of(&self, seq: u64) -> Option<WindowId> {
        self.from.get(&seq).copied()
    }
}

#[allow(clippy::unnecessary_wraps)]
fn goto_definition(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let now = ctx.now();
    ctx.editor_mut().ask_goto(GotoKind::Definition, now);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn goto_declaration(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let now = ctx.now();
    ctx.editor_mut().ask_goto(GotoKind::Declaration, now);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn goto_type_definition(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let now = ctx.now();
    ctx.editor_mut().ask_goto(GotoKind::TypeDefinition, now);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn goto_implementation(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let now = ctx.now();
    ctx.editor_mut().ask_goto(GotoKind::Implementation, now);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn goto_references(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let now = ctx.now();
    ctx.editor_mut().ask_goto(GotoKind::References, now);
    Ok(())
}

impl Editor {
    /// The focused document, its encoding and its server's features; the
    /// message to show without a running server: what its servers are
    /// doing, or that it has none.
    pub(crate) fn served(&self) -> Result<(DocumentId, PositionEncoding, ServerFeatures), String> {
        let document = self.focused_view().document();
        let doc = self.focused_document();
        match (&doc.features, &doc.synced) {
            (Some(features), Some(synced)) => Ok((document, synced.encoding, features.clone())),
            _ => Err(self
                .no_server(document)
                .unwrap_or_else(|| NO_SERVER.to_owned())),
        }
    }

    /// A new ask at the focused view's primary range, its pending
    /// changes sent first.
    pub(crate) fn new_ask(&mut self, document: DocumentId) -> Ask {
        self.flush_changes(document);
        let seq = self.asks.next_seq(self.window.id);
        Ask {
            seq,
            document,
            version: self.focused_document().version(),
            view: self.window.focused,
            range: self.focused_view().selection().primary(),
        }
    }

    /// The primary cursor in code units of `encoding`.
    pub(crate) fn cursor_position(&self, encoding: PositionEncoding) -> LineCol {
        let text = self.focused_document().text().slice(..);
        let pos = cursor::cursor_position(text, self.focused_view().selection().primary());
        sync::position(text, pos, encoding)
    }

    /// Whether the user is still where `ask` was made.
    pub(crate) fn still_at(&self, ask: &Ask) -> bool {
        self.is_current(ask.document, ask.version)
            && self.window.focused == ask.view
            && self.focused_view().document() == ask.document
            && self.focused_view().selection().primary() == ask.range
    }

    pub(crate) fn ask_goto(&mut self, kind: GotoKind, now: Instant) {
        let (document, encoding, features) = match self.served() {
            Ok(served) => served,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        if !kind.offered(&features) {
            self.set_message(format!("the language server has no {}", kind.feature()));
            return;
        }
        let ask = self.new_ask(document);
        let position = self.cursor_position(encoding);
        self.requests.push(Request::Goto {
            document,
            version: ask.version,
            seq: ask.seq,
            kind,
            position,
        });
        self.asks.goto = Some((kind, ask, now));
    }

    /// The answer to `Request::Goto`: one place is gone to, several (and
    /// references always) open a picker. Dropped unless it is the latest
    /// asked and the user stayed where it was asked; one that took
    /// `LATE` or longer is said to have come. True when taken.
    pub(crate) fn goto_result_here(
        &mut self,
        seq: u64,
        result: Result<Vec<Location>, ServerFailure>,
        now: Instant,
    ) -> bool {
        let Some((kind, ask, at)) = self.asks.goto.take_if(|(_, ask, _)| ask.seq == seq) else {
            return false;
        };
        let here = self.still_at(&ask);
        let late = now.saturating_duration_since(at) >= LATE;
        if !(here || late && self.documents.contains_key(&ask.document)) {
            return false;
        }
        let locations = match result {
            Ok(locations) => locations,
            Err(failure) => {
                self.show_failure(failure);
                return true;
            }
        };
        if !here && !locations.is_empty() {
            self.set_message(format!(
                "the {} came after the cursor moved",
                kind.feature()
            ));
            return true;
        }
        match locations.as_slice() {
            [] if kind == GotoKind::References => self.set_message("no references found"),
            [] => self.set_message(format!("no {} found", kind.feature())),
            [one] if kind != GotoKind::References => {
                let spot = self.location_spot(one);
                self.push_jump(self.window.focused);
                if let Err(err) = self.go_to_spot(spot) {
                    self.set_message(err.to_string());
                }
                self.scroll_to_cursor(self.window.focused);
            }
            _ => {
                let items = locations
                    .iter()
                    .map(|location| {
                        Item::new(
                            self.location_cells(location),
                            Target::Spot(self.location_spot(location)),
                        )
                    })
                    .collect();
                self.open_location_picker(kind.title(), items);
            }
        }
        true
    }

    /// A picker titled `title` of places the binary found, each shown
    /// as its cells; choosing one goes to its location.
    pub fn open_locations(&mut self, title: &'static str, rows: Vec<(Vec<Cell>, Location)>) {
        let items = rows
            .into_iter()
            .map(|(cells, location)| Item::new(cells, Target::Spot(self.location_spot(&location))))
            .collect();
        self.open_location_picker(title, items);
    }

    fn open_location_picker(&mut self, title: &'static str, items: crate::picker::Items) {
        self.open_picker(PickerKind::Locations { title }, items, false);
    }

    /// The place `<name>:<line>:<column>` and the line's text, one-based,
    /// or `<name>:<line>` when only the line is known.
    pub(crate) fn location_cells(&self, location: &Location) -> [Cell; 3] {
        let name = self.relative(&location.path);
        let (place, text) = match &location.text {
            Some(text) => (
                format!("{name}:{}:{}", location.line + 1, location.column + 1),
                text.trim().to_owned(),
            ),
            None => (format!("{name}:{}", location.line + 1), String::new()),
        };
        [
            Cell::file_icon(&name),
            Cell::matched(place),
            Cell::new(text, CellStyle::Dim, true),
        ]
    }

    /// The spot a location jumps to: in its document while it is open,
    /// else in its file once opened, at the start of its line when only
    /// the line is known.
    pub(crate) fn location_spot(&self, location: &Location) -> Spot {
        let selection = location.range.map_or_else(
            || Selection::point(0),
            |(start, end)| Selection::single(start, end),
        );
        let open = location
            .document
            .filter(|id| {
                self.documents
                    .get(id)
                    .is_some_and(|doc| doc.path() == Some(location.path.as_path()))
            })
            .or_else(|| self.document_at(&location.path));
        match open {
            Some(id) => Spot {
                at: Where::Open(id),
                selection: if location.range.is_some() {
                    selection
                } else {
                    let text = self.documents[&id].text().slice(..);
                    let line = location.line.min(text.len_lines() - 1);
                    Selection::point(text.line_to_char(line))
                },
            },
            None => Spot {
                at: Where::Closed {
                    path: location.path.clone(),
                    line: location.line,
                    column: location.column,
                },
                selection,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    fn both(text: &str, start: (usize, usize), end: (usize, usize), encoding: PositionEncoding) {
        let rope = Rope::from_str(text);
        let slice = rope.slice(..);
        let path = PathBuf::from("/a");
        let fast = Location::from_units(
            path.clone(),
            None,
            slice,
            LineCol::new(start.0, start.1),
            LineCol::new(end.0, end.1),
            encoding,
        );
        let from = clamped_char(slice, start.0, start.1, encoding);
        let to = clamped_char(slice, end.0, end.1, encoding).max(from);
        assert_eq!(
            fast,
            Location::in_text(path, None, slice, from, to),
            "{text:?} {start:?} {end:?}"
        );
    }

    #[test]
    fn units_give_what_chars_give() {
        let text = "a\né😀x y\r\n  ́e z\nlast";
        for encoding in [
            PositionEncoding::Utf8,
            PositionEncoding::Utf16,
            PositionEncoding::Utf32,
        ] {
            for line in 0..6 {
                for col in [0, 1, 2, 3, 5, 6, 7, 300] {
                    for (end_line, end_col) in [(line, col + 2), (line + 1, 1), (line, 0), (9, 0)] {
                        both(text, (line, col), (end_line, end_col), encoding);
                    }
                }
            }
        }
        let long = format!("{}x\n", "é".repeat(400));
        both(&long, (0, 500), (0, 502), PositionEncoding::Utf8);
        both(&long, (0, 10), (0, 900), PositionEncoding::Utf16);
    }
}
